//! Materializing documents from the database into workspace files (PLAN-0007, ADR-0008).
//!
//! Files with local edits are never overwritten: their index hash no longer matches. The
//! three-way merge for those arrives with M6; until then they are reported.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::doc::build::{self, BuildOptions};
use crate::doc::{self, Document, lists, wiki};
use crate::store::{DocumentRow, Store, StoreError};
use crate::workspace::Kind as WsKind;

#[derive(Debug, thiserror::Error)]
pub enum FilesError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("{0}: {1}")]
    Io(PathBuf, #[source] io::Error),
}

impl From<rusqlite::Error> for FilesError {
    fn from(error: rusqlite::Error) -> Self {
        FilesError::Store(StoreError::from(error))
    }
}

pub type Result<T, E = FilesError> = std::result::Result<T, E>;

/// What happened to the files.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FilesReport {
    pub written: usize,
    pub moved: usize,
    pub removed: usize,
    pub unchanged: usize,
    /// Files edited locally and changed on the server that need a manual merge (lists).
    pub modified: Vec<String>,
    /// Files edited locally whose remote changes were merged in.
    pub merged: Vec<String>,
    /// Merged files that now contain conflicts (`conflicts:` block or markers).
    pub conflicted: Vec<String>,
    /// Locally edited files that do not parse; left untouched.
    pub invalid: Vec<String>,
    pub warnings: Vec<String>,
}

/// blake3 hex of `bytes`.
pub fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

struct Desired {
    kind: &'static str,
    key: String,
    place: Place,
    text: String,
    base: String,
    remote_updated_at: Option<String>,
}

enum Place {
    Dir { dir: &'static str, name: String },
    Fixed(PathBuf),
}

/// Directory of an MR/issue by state.
pub fn state_dir(kind: doc::Kind, state: &str) -> &'static str {
    match (kind, state) {
        (doc::Kind::Mr, "merged" | "closed") => "mrs/closed",
        (doc::Kind::Mr, _) => "mrs/active",
        (doc::Kind::Issue, "closed") => "issues/closed",
        (doc::Kind::Issue, _) => "issues/open",
    }
}

fn desired_document(document: &Document) -> Desired {
    let kind = document.kind();
    let iid = document.iid.unwrap_or_default();
    let meta_updated = document
        .meta
        .as_ref()
        .and_then(|m| m.get("updated_at"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    Desired {
        kind: match kind {
            doc::Kind::Mr => "mr",
            doc::Kind::Issue => "issue",
        },
        key: iid.to_string(),
        place: Place::Dir {
            dir: state_dir(kind, &document.state),
            name: format!("{iid}-{}.md", doc::slug(&document.title)),
        },
        text: doc::render(document),
        base: serde_json::to_string(document).expect("documents serialize"),
        remote_updated_at: meta_updated,
    }
}

fn iids(store: &Store, table: &str) -> Result<Vec<i64>> {
    let mut stmt = store.connection().prepare(&format!(
        "SELECT iid FROM {table} WHERE deleted_at IS NULL ORDER BY iid"
    ))?;
    let rows = stmt.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn collect(
    store: &Store,
    workspace_kind: WsKind,
    options: BuildOptions,
    report: &mut FilesReport,
) -> Result<Vec<Desired>> {
    let mut out = Vec::new();
    let project = workspace_kind == WsKind::Project;
    if project {
        for iid in iids(store, "merge_requests")? {
            if let Some(d) = build::mr_document(store, iid, options)? {
                out.push(desired_document(&d));
            }
        }
        for iid in iids(store, "issues")? {
            if let Some(d) = build::issue_document(store, iid, options)? {
                out.push(desired_document(&d));
            }
        }
        let mut stmt = store
            .connection()
            .prepare("SELECT slug, format, content FROM wiki_pages ORDER BY slug")?;
        let pages = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for page in pages {
            let (slug, format, content) = page?;
            match wiki::path_for(&slug, &format) {
                Some(path) => {
                    let mut text = content.replace("\r\n", "\n");
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                    out.push(Desired {
                        kind: "wiki",
                        key: slug,
                        place: Place::Fixed(path),
                        base: serde_json::json!({"format": format, "content": text}).to_string(),
                        text,
                        remote_updated_at: None,
                    });
                }
                None => report.warnings.push(format!(
                    "wiki page {slug:?} has an unsafe path; not written"
                )),
            }
        }
    }
    let labels = lists::labels_from_db(store, project)?;
    out.push(Desired {
        kind: "labels",
        key: "labels".into(),
        place: Place::Fixed(PathBuf::from("labels.yaml")),
        text: lists::render_labels(&labels),
        base: serde_json::to_string(&labels).expect("serializes"),
        remote_updated_at: None,
    });
    let milestones = lists::milestones_from_db(store, project)?;
    out.push(Desired {
        kind: "milestones",
        key: "milestones".into(),
        place: Place::Fixed(PathBuf::from("milestones.yaml")),
        text: lists::render_milestones(&milestones),
        base: serde_json::to_string(&milestones).expect("serializes"),
        remote_updated_at: None,
    });
    Ok(out)
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// Write `text` to `path` atomically, creating parent directories.
pub fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let err = |e| FilesError::Io(path.to_path_buf(), e);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(err)?;
    }
    let tmp = path.with_extension("gled-tmp");
    fs::write(&tmp, text).map_err(err)?;
    fs::rename(&tmp, path).map_err(err)
}

/// Copy `text` (the current content of `relative`) to `.gled/backups/<UTC timestamp>/<relative>`.
pub fn backup(root: &Path, relative: &str, text: &str) -> Result<PathBuf> {
    let ts = jiff::Timestamp::now()
        .strftime("%Y%m%dT%H%M%SZ")
        .to_string();
    let dest = root.join(".gled/backups").join(ts).join(relative);
    write_atomic(&dest, text)?;
    Ok(dest)
}

#[allow(clippy::too_many_arguments)]
fn merge_into(
    root: &Path,
    store: &Store,
    row: &DocumentRow,
    current: &str,
    desired: &Desired,
    target: &Path,
    remote_hash: &str,
    report: &mut FilesReport,
) -> Result<()> {
    let merged: Option<(String, bool)> = match desired.kind {
        "mr" | "issue" => {
            let kind = if desired.kind == "mr" {
                doc::Kind::Mr
            } else {
                doc::Kind::Issue
            };
            let base: Option<Document> = serde_json::from_str(&row.base).ok();
            let remote: Option<Document> = serde_json::from_str(&desired.base).ok();
            match (doc::parse(kind, current), base, remote) {
                (Err(e), _, _) => {
                    report.invalid.push(format!("{}: {e}", row.path));
                    return Ok(());
                }
                (Ok(local), Some(base), Some(remote)) => {
                    let m = crate::merge::merge_documents(&base, &local, &remote);
                    for w in &m.warnings {
                        report.warnings.push(format!("{}: {w}", row.path));
                    }
                    Some((
                        doc::render(&m.doc),
                        crate::merge::has_conflict_blocks(&m.doc),
                    ))
                }
                _ => None,
            }
        }
        "wiki" => {
            let content = |base: &str| -> Option<String> {
                serde_json::from_str::<serde_json::Value>(base)
                    .ok()?
                    .get("content")?
                    .as_str()
                    .map(str::to_string)
            };
            match content(&row.base) {
                Some(base) => {
                    let (text, conflict) = crate::merge::merge_text(&base, current, &desired.text);
                    let mut text = text;
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                    Some((text, conflict))
                }
                None => None,
            }
        }
        _ => None,
    };
    let Some((text, conflict)) = merged else {
        report.modified.push(row.path.clone());
        return Ok(());
    };
    backup(root, &row.path, current)?;
    write_atomic(&root.join(target), &text)?;
    let new_path = path_text(target);
    if new_path != row.path {
        remove_file(root, &root.join(&row.path))?;
    }
    // With the remote hash the file stays modified, so the next pull merges again (ADR-0008).
    store.put_document(&DocumentRow {
        path: new_path.clone(),
        kind: desired.kind.to_string(),
        key: desired.key.clone(),
        base: desired.base.clone(),
        hash: remote_hash.to_string(),
        remote_updated_at: desired.remote_updated_at.clone(),
    })?;
    if conflict {
        report.conflicted.push(new_path.clone());
    }
    report.merged.push(new_path);
    Ok(())
}

/// Remove `path` and then empty parent directories up to (not including) `root`.
pub fn remove_file(root: &Path, path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(FilesError::Io(path.to_path_buf(), e)),
    }
    let mut dir = path.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
    Ok(())
}

enum FileState {
    Missing,
    Unmodified,
    Modified(String),
}

fn file_state(root: &Path, row: &DocumentRow) -> Result<FileState> {
    let path = root.join(&row.path);
    match fs::read(&path) {
        Ok(bytes) if hash(&bytes) == row.hash => Ok(FileState::Unmodified),
        Ok(bytes) => Ok(FileState::Modified(
            String::from_utf8_lossy(&bytes).into_owned(),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(FileState::Missing),
        Err(e) => Err(FilesError::Io(path, e)),
    }
}

/// Bring the workspace files in line with the database.
pub fn materialize(
    root: &Path,
    store: &Store,
    workspace_kind: WsKind,
    options: BuildOptions,
) -> Result<FilesReport> {
    let mut report = FilesReport::default();
    let desired = collect(store, workspace_kind, options, &mut report)?;
    let mut keep: BTreeSet<(String, String)> = BTreeSet::new();
    for d in desired {
        keep.insert((d.kind.to_string(), d.key.clone()));
        apply(root, store, d, &mut report)?;
    }
    for row in store.documents()? {
        if keep.contains(&(row.kind.clone(), row.key.clone()))
            || !managed(&row.kind, workspace_kind)
        {
            continue;
        }
        match file_state(root, &row)? {
            FileState::Modified(_) => report.warnings.push(format!(
                "{} was deleted on the server but has local edits; kept (delete it yourself if no longer needed)",
                row.path
            )),
            _ => {
                remove_file(root, &root.join(&row.path))?;
                store.delete_document(&row.kind, &row.key)?;
                report.removed += 1;
            }
        }
    }
    Ok(report)
}

fn managed(kind: &str, workspace_kind: WsKind) -> bool {
    match workspace_kind {
        WsKind::Project => true,
        _ => matches!(kind, "labels" | "milestones"),
    }
}

fn apply(root: &Path, store: &Store, desired: Desired, report: &mut FilesReport) -> Result<()> {
    let new_hash = hash(desired.text.as_bytes());
    let existing = store.document(desired.kind, &desired.key)?;
    let target_for = |current: Option<&str>| -> PathBuf {
        match &desired.place {
            Place::Fixed(p) => p.clone(),
            Place::Dir { dir, name } => {
                let file = current
                    .and_then(|c| {
                        Path::new(c)
                            .file_name()
                            .map(|f| f.to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| name.clone());
                Path::new(dir).join(file)
            }
        }
    };
    let row_for = |path: &Path| DocumentRow {
        path: path_text(path),
        kind: desired.kind.to_string(),
        key: desired.key.clone(),
        base: desired.base.clone(),
        hash: new_hash.clone(),
        remote_updated_at: desired.remote_updated_at.clone(),
    };
    match existing {
        None => {
            let target = target_for(None);
            let abs = root.join(&target);
            if let Ok(current) = fs::read_to_string(&abs)
                && current != desired.text
            {
                report.warnings.push(format!(
                    "{} exists but is not tracked by gled; not overwritten (move it away and pull again)",
                    path_text(&target)
                ));
                return Ok(());
            }
            write_atomic(&abs, &desired.text)?;
            store.put_document(&row_for(&target))?;
            report.written += 1;
        }
        Some(row) => {
            let target = target_for(Some(&row.path));
            match file_state(root, &row)? {
                FileState::Modified(current) => {
                    if current == desired.text {
                        store.put_document(&DocumentRow {
                            path: row.path.clone(),
                            ..row_for(&target)
                        })?;
                        report.unchanged += 1;
                    } else if row.base == desired.base && path_text(&target) == row.path {
                        report.unchanged += 1;
                    } else {
                        merge_into(
                            root, store, &row, &current, &desired, &target, &new_hash, report,
                        )?;
                    }
                }
                state => {
                    let moved = path_text(&target) != row.path;
                    let missing = matches!(state, FileState::Missing);
                    if !moved && !missing && row.hash == new_hash {
                        if row.base != desired.base {
                            store.put_document(&row_for(&target))?;
                        }
                        report.unchanged += 1;
                        return Ok(());
                    }
                    write_atomic(&root.join(&target), &desired.text)?;
                    if moved {
                        remove_file(root, &root.join(&row.path))?;
                        report.moved += 1;
                    } else {
                        report.written += 1;
                    }
                    store.put_document(&row_for(&target))?;
                }
            }
        }
    }
    Ok(())
}
