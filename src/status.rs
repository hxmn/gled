//! Local and remote status of a project workspace (plan 0008).

use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use crate::api::endpoints::data as ep;
use crate::api::{Client, Request};
use crate::changes::{self, Change, ListChange};
use crate::doc::{self, Document, lists, wiki};
use crate::files::hash;
use crate::merge::{doc_has_conflicts, has_markers};
use crate::store::{DocRow, Store, StoreError};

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

fn doc_kind(kind: &str) -> Option<doc::Kind> {
    match kind {
        "mr" => Some(doc::Kind::Mr),
        "issue" => Some(doc::Kind::Issue),
        _ => None,
    }
}

/// Status of one tracked file, or `None` if it is clean.
pub fn tracked_entry(root: &Path, row: &DocRow, me: Option<&str>) -> Option<Entry> {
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
            let kind = doc_kind(&row.kind)?;
            let local = match doc::parse(kind, &text) {
                Ok(d) => d,
                Err(e) => return Some(Entry::new(&row.path, '!', &row.kind, e.to_string())),
            };
            let base: Document = serde_json::from_str(&row.base).ok()?;
            if doc_has_conflicts(&local) {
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
            let ch = changes::doc_changes(&base, &local, me);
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

fn files_under(root: &Path, rel: &str) -> Vec<PathBuf> {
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
    walk(&root.join(rel), &mut out);
    out.sort();
    out
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root)
        .unwrap_or(p)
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
            let r = rel(root, &p);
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
        let r = rel(root, &p);
        if store.doc_by_path(&r)?.is_some() {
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
        .doc_all()?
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

async fn count(client: &Client, req: Request) -> crate::api::Result<(u64, bool)> {
    let resp = client.send(&req.query("per_page", 1)).await?;
    match resp.header("x-total").and_then(|t| t.parse().ok()) {
        Some(n) => Ok((n, false)),
        None => {
            let n = resp.body.as_array().map_or(0, |a| a.len() as u64);
            Ok((n, n > 0))
        }
    }
}

/// Ask GitLab what changed since the watermarks in `store` (cheap: one request per resource).
pub async fn remote_status(
    client: &Client,
    pid: u64,
    wm_mrs: Option<String>,
    wm_issues: Option<String>,
    wm_pipelines: Option<String>,
) -> crate::api::Result<RemoteStatus> {
    let mut st = RemoteStatus::default();
    if let Some(w) = &wm_mrs {
        let (n, c) = count(client, ep::merge_requests(pid, "all", Some(w))).await?;
        st.merge_requests = n;
        st.capped |= c;
    }
    if let Some(w) = &wm_issues {
        let (n, c) = count(client, ep::issues(pid, "all", Some(w))).await?;
        st.issues = n;
        st.capped |= c;
    }
    if let Some(w) = &wm_pipelines {
        let (n, c) = count(client, ep::pipelines(pid, Some(w), false)).await?;
        st.pipelines = n;
        st.capped |= c;
    }
    // Comments do not bump updated_at (ADR-0015): count comment events newer than the watermark.
    let earliest = crate::sync::earlier(wm_mrs.clone(), wm_issues.clone());
    if let Some(w) = earliest
        && let Some(day) = crate::sync::day_before(&w)
    {
        let events = client
            .send(&ep::comment_events(pid, &day).query("per_page", 100))
            .await?
            .body;
        let since: Option<jiff::Timestamp> = w.parse().ok();
        st.comments = events
            .as_array()
            .map(|a| {
                a.iter()
                    .filter(|e| {
                        let at: Option<jiff::Timestamp> = e
                            .get("created_at")
                            .and_then(Value::as_str)
                            .and_then(|t| t.parse().ok());
                        matches!((at, since), (Some(a), Some(s)) if a > s)
                    })
                    .count() as u64
            })
            .unwrap_or(0);
    }
    Ok(st)
}
