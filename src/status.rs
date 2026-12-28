//! Local and remote status of a project workspace (PLAN-0008).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::api::endpoints::read as ep;
use crate::api::{Client, Request};
use crate::changes::{self, Change, ListChange};
use crate::doc::{self, Document, lists, wiki};
use crate::files::hash;
use crate::merge::{has_conflict_blocks, has_markers};
use crate::store::{DocumentRow, Store, StoreError};

/// One line of `gled status`.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub path: String,
    /// `M` modified, `A` added, `D` deleted, `C` conflict, `!` invalid.
    pub code: char,
    pub kind: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub list_changes: Vec<ListChange>,
}

impl Entry {
    fn new(path: &str, code: char, kind: &str, summary: impl Into<String>) -> Self {
        Self {
            path: path.to_string(),
            code,
            kind: kind.to_string(),
            summary: summary.into(),
            changes: Vec::new(),
            list_changes: Vec::new(),
        }
    }
}

fn document_kind(kind: &str) -> Option<doc::Kind> {
    match kind {
        "mr" => Some(doc::Kind::Mr),
        "issue" => Some(doc::Kind::Issue),
        _ => None,
    }
}

/// Status of one tracked file, or `None` if it is clean.
pub fn tracked_entry(root: &Path, row: &DocumentRow, me: Option<&str>) -> Option<Entry> {
    let path = root.join(&row.path);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => {
            let summary = match row.kind.as_str() {
                "wiki" => "deleted locally: `gled push` deletes the wiki page",
                "mr" | "issue" => {
                    "file deleted locally; `gled pull` or `gled restore` brings it back"
                }
                _ => "file deleted locally; `gled restore` brings it back",
            };
            return Some(Entry::new(&row.path, 'D', &row.kind, summary));
        }
    };
    if hash(text.as_bytes()) == row.hash {
        return None;
    }
    match row.kind.as_str() {
        "mr" | "issue" => {
            let kind = document_kind(&row.kind)?;
            let local = match doc::parse(kind, &text) {
                Ok(d) => d,
                Err(e) => return Some(Entry::new(&row.path, '!', &row.kind, e.to_string())),
            };
            let base: Document = serde_json::from_str(&row.base).ok()?;
            if has_conflict_blocks(&local) {
                let mut what: Vec<String> = local
                    .conflicts
                    .as_ref()
                    .and_then(Value::as_object)
                    .map(|o| o.keys().cloned().collect())
                    .unwrap_or_default();
                if has_markers(&local.description) {
                    what.push("description (markers)".into());
                }
                if local
                    .threads
                    .iter()
                    .any(|t| t.notes.iter().any(|n| has_markers(&n.body)))
                {
                    what.push("comments (markers)".into());
                }
                return Some(Entry::new(
                    &row.path,
                    'C',
                    &row.kind,
                    format!("conflicts: {}", what.join(", ")),
                ));
            }
            let ch = changes::document_changes(&base, &local, me);
            if ch.is_empty() {
                return None;
            }
            let mut e = Entry::new(&row.path, 'M', &row.kind, changes::summary(&ch));
            e.changes = ch;
            Some(e)
        }
        "wiki" => {
            let base: Value = serde_json::from_str(&row.base).ok()?;
            if base.get("content").and_then(Value::as_str) == Some(text.as_str()) {
                return None;
            }
            let code = if has_markers(&text) { 'C' } else { 'M' };
            Some(Entry::new(
                &row.path,
                code,
                "wiki",
                if code == 'C' {
                    "conflict markers in page"
                } else {
                    "page content"
                },
            ))
        }
        "labels" | "milestones" => {
            let ch = if row.kind == "labels" {
                let base: Vec<lists::LabelEntry> = serde_json::from_str(&row.base).ok()?;
                match lists::parse_labels(&text) {
                    Ok(local) => changes::label_changes(&base, &local),
                    Err(e) => return Some(Entry::new(&row.path, '!', &row.kind, e.to_string())),
                }
            } else {
                let base: Vec<lists::MilestoneEntry> = serde_json::from_str(&row.base).ok()?;
                match lists::parse_milestones(&text) {
                    Ok(local) => changes::milestone_changes(&base, &local),
                    Err(e) => return Some(Entry::new(&row.path, '!', &row.kind, e.to_string())),
                }
            };
            if ch.is_empty() {
                return None;
            }
            let mut e = Entry::new(&row.path, 'M', &row.kind, changes::list_summary(&ch));
            e.list_changes = ch;
            Some(e)
        }
        _ => None,
    }
}

fn files_under(root: &Path, relative: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join(relative), &mut out);
    out.sort();
    out
}

fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Untracked files that `push` would create.
pub fn untracked_entries(root: &Path, store: &Store) -> Result<Vec<Entry>, StoreError> {
    let mut out = Vec::new();
    for (dir, kind) in [("mrs/new", doc::Kind::Mr), ("issues/new", doc::Kind::Issue)] {
        for p in files_under(root, dir) {
            if p.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let r = relative_path(root, &p);
            let k = if kind == doc::Kind::Mr { "mr" } else { "issue" };
            match fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|t| doc::parse(kind, &t).map_err(|e| e.to_string()))
            {
                Ok(d) => {
                    let what = if kind == doc::Kind::Mr {
                        "merge request"
                    } else {
                        "issue"
                    };
                    out.push(Entry::new(&r, 'A', k, format!("new {what} {:?}", d.title)));
                }
                Err(e) => out.push(Entry::new(&r, '!', k, e)),
            }
        }
    }
    for p in files_under(root, "wiki") {
        let r = relative_path(root, &p);
        if store.document_by_path(&r)?.is_some() {
            continue;
        }
        match wiki::slug_for(Path::new(&r)) {
            Some((slug, _)) => out.push(Entry::new(
                &r,
                'A',
                "wiki",
                format!("new wiki page {slug:?}"),
            )),
            None => out.push(Entry::new(
                &r,
                '!',
                "wiki",
                "not a wiki page (use .md, .adoc, .org or .rdoc)",
            )),
        }
    }
    Ok(out)
}

/// All local changes of a project (or root) workspace, sorted by path.
pub fn local_status(
    root: &Path,
    store: &Store,
    me: Option<&str>,
) -> Result<Vec<Entry>, StoreError> {
    let mut out: Vec<Entry> = store
        .documents()?
        .iter()
        .filter_map(|row| tracked_entry(root, row, me))
        .collect();
    out.extend(untracked_entries(root, store)?);
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

/// Remote changes since the last pull (counts; `capped` when GitLab omits totals).
#[derive(Debug, Clone, Default, Serialize)]
pub struct RemoteStatus {
    pub merge_requests: u64,
    pub issues: u64,
    pub pipelines: u64,
    pub comments: u64,
    pub capped: bool,
    pub last_pull: Option<String>,
}

impl RemoteStatus {
    pub fn is_empty(&self) -> bool {
        self.merge_requests + self.issues + self.pipelines + self.comments == 0
    }
}

/// What the local database already knows, to discount items that changed only because gled
/// itself synced or pushed them.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// `(iid, updated_at)` of MRs and issues.
    pub mrs: std::collections::BTreeMap<i64, String>,
    pub issues: std::collections::BTreeMap<i64, String>,
    /// `(id, updated_at)` of pipelines.
    pub pipelines: std::collections::BTreeMap<i64, String>,
    pub note_ids: std::collections::BTreeSet<i64>,
}

impl Known {
    pub fn load(store: &Store) -> Result<Self, StoreError> {
        let map = |sql: &str| -> Result<std::collections::BTreeMap<i64, String>, StoreError> {
            let mut st = store.connection().prepare(sql)?;
            let rows = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let mut st = store.connection().prepare("SELECT id FROM notes")?;
        let note_ids = st
            .query_map([], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            mrs: map("SELECT iid, updated_at FROM merge_requests WHERE deleted_at IS NULL")?,
            issues: map("SELECT iid, updated_at FROM issues WHERE deleted_at IS NULL")?,
            pipelines: map("SELECT id, updated_at FROM pipelines")?,
            note_ids,
        })
    }
}

async fn count_new(
    client: &Client,
    request: Request,
    key: &str,
    known: &std::collections::BTreeMap<i64, String>,
) -> crate::api::Result<(u64, bool)> {
    let resp = client.send(&request.query("per_page", 100)).await?;
    let items = resp.body.as_array().cloned().unwrap_or_default();
    let capped = items.len() >= 100;
    let n = items
        .iter()
        .filter(|x| {
            let k = x.get(key).and_then(Value::as_i64).unwrap_or_default();
            let at = x
                .get("updated_at")
                .and_then(Value::as_str)
                .unwrap_or_default();
            known.get(&k).map(String::as_str) != Some(at)
        })
        .count() as u64;
    Ok((n, capped))
}

/// Ask GitLab what changed since the watermarks, ignoring what the database already has.
pub async fn remote_status(
    client: &Client,
    project_id: u64,
    mrs_watermark: Option<String>,
    issues_watermark: Option<String>,
    pipelines_watermark: Option<String>,
    known: &Known,
) -> crate::api::Result<RemoteStatus> {
    let mut st = RemoteStatus::default();
    if let Some(w) = &mrs_watermark {
        let (n, c) = count_new(
            client,
            ep::merge_requests(project_id, "all", Some(w)),
            "iid",
            &known.mrs,
        )
        .await?;
        st.merge_requests = n;
        st.capped |= c;
    }
    if let Some(w) = &issues_watermark {
        let (n, c) = count_new(
            client,
            ep::issues(project_id, "all", Some(w)),
            "iid",
            &known.issues,
        )
        .await?;
        st.issues = n;
        st.capped |= c;
    }
    if let Some(w) = &pipelines_watermark {
        let (n, c) = count_new(
            client,
            ep::pipelines(project_id, Some(w), false),
            "id",
            &known.pipelines,
        )
        .await?;
        st.pipelines = n;
        st.capped |= c;
    }
    // Comments do not bump `updated_at`, so new ones are counted from events (ADR-0015).
    let earliest = crate::sync::earlier(mrs_watermark.clone(), issues_watermark.clone());
    if let Some(w) = earliest
        && let Some(day) = crate::sync::day_before(&w)
    {
        let events = client
            .send(&ep::comment_events(project_id, &day).query("per_page", 100))
            .await?
            .body;
        st.comments = events
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|e| {
                        e.get("target_id")
                            .and_then(Value::as_i64)
                            .is_some_and(|id| !known.note_ids.contains(&id))
                    })
                    .count() as u64
            })
            .unwrap_or(0);
    }
    Ok(st)
}
