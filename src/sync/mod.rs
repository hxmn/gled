//! `gled pull`: fill the workspace database from GitLab (PLAN-0006, ADR-0006/0008/0015).

mod groups;
pub mod root;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::api::version::GitlabVersion;
use crate::api::{ApiError, Client};
use crate::config::Config;
use crate::store::{Store, StoreError};
use crate::workspace::Workspace;

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Api(#[from] ApiError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Sql(#[from] rusqlite::Error),
    #[error("{0}")]
    Other(String),
}

impl From<tokio::task::JoinError> for SyncError {
    fn from(error: tokio::task::JoinError) -> Self {
        SyncError::Other(format!("internal task failed: {error}"))
    }
}

pub type Result<T, E = SyncError> = std::result::Result<T, E>;

/// Shared access to a workspace database from async code: closures run on the blocking pool.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Store>>);

impl Db {
    pub fn new(store: Store) -> Self {
        Self(Arc::new(Mutex::new(store)))
    }

    pub async fn run<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        let db = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let store = db
                .lock()
                .map_err(|_| SyncError::Other("database lock poisoned".into()))?;
            f(&store)
        })
        .await?
    }

    /// Run `f` inside a transaction.
    pub async fn transact<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static,
    {
        self.run(move |s| {
            let tx = s.connection().unchecked_transaction()?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
        .await
    }
}

/// Resource groups of a project pull (PLAN-0006).
pub const GROUPS: &[&str] = &[
    "project",
    "members",
    "labels",
    "milestones",
    "repo",
    "wiki",
    "mrs",
    "issues",
    "ci",
    "deployments",
    "environments",
    "schedules",
    "variables",
    "packages",
];

/// What to fetch, from config and flags.
#[derive(Debug, Clone)]
pub struct Options {
    pub full: bool,
    pub only: Option<BTreeSet<String>>,
    pub fetch_approvals: bool,
    pub resource_events: bool,
    /// `None` = all pipeline history.
    pub ci_since: Option<Duration>,
    pub keep_variable_values: bool,
    pub artifacts: bool,
    pub packages: bool,
    pub max_blob: u64,
    pub reconcile_every: Duration,
    /// `fetch.users=all`: list every user in instance roots.
    pub users_all: bool,
    /// `render.system_notes`.
    pub render_system_notes: bool,
    pub version: GitlabVersion,
}

impl Options {
    pub fn from_config(
        config: &Config,
        version: GitlabVersion,
        full: bool,
        only: Option<BTreeSet<String>>,
    ) -> Self {
        Self {
            full,
            only,
            fetch_approvals: config.bool("fetch.approvals"),
            resource_events: config.bool("fetch.resource_events"),
            ci_since: match config.str("fetch.pipelines.since") {
                Some("all") => None,
                _ => config.duration("fetch.pipelines.since"),
            },
            keep_variable_values: config.bool("fetch.ci_variable_values"),
            artifacts: config.bool("fetch.artifacts"),
            packages: config.bool("fetch.packages"),
            max_blob: config.size("fetch.max_blob_size").unwrap_or(100 << 20),
            reconcile_every: config
                .duration("sync.reconcile_every")
                .unwrap_or(Duration::from_secs(7 * 86400)),
            users_all: config.str("fetch.users") == Some("all"),
            render_system_notes: config.bool("render.system_notes"),
            version,
        }
    }

    pub fn wants(&self, group: &str) -> bool {
        self.only.as_ref().is_none_or(|o| o.contains(group))
    }
}

/// Parse `--only a,b` (validating names).
pub fn parse_only(text: &str) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if !GROUPS.contains(&part) {
            return Err(format!(
                "unknown group {part:?}; known: {}",
                GROUPS.join(", ")
            ));
        }
        out.insert(part.to_string());
    }
    if out.is_empty() {
        return Err("--only needs at least one group".into());
    }
    Ok(out)
}

/// Outcome of one resource group.
#[derive(Debug, Clone, Serialize)]
pub struct GroupReport {
    pub group: &'static str,
    pub items: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl GroupReport {
    fn ok(group: &'static str, items: usize) -> Self {
        Self {
            group,
            items: items as u64,
            detail: None,
            skipped: None,
            error: None,
        }
    }
    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }
    fn skipped(group: &'static str, why: impl Into<String>) -> Self {
        Self {
            group,
            items: 0,
            detail: None,
            skipped: Some(why.into()),
            error: None,
        }
    }
    fn failed(group: &'static str, error: &SyncError) -> Self {
        Self {
            group,
            items: 0,
            detail: None,
            skipped: None,
            error: Some(error.to_string()),
        }
    }
}

/// Outcome of pulling one project.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectReport {
    pub project: String,
    pub dir: PathBuf,
    pub groups: Vec<GroupReport>,
    pub requests: u64,
    pub seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<crate::files::FilesReport>,
}

impl ProjectReport {
    pub fn failed(&self) -> bool {
        self.error.is_some() || self.groups.iter().any(|g| g.error.is_some())
    }
}

/// One progress event of a pull. Library code never prints; the CLI renders these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<'a> {
    /// A step of a group/instance root of its own: `group`, `users`, `projects`.
    Phase(&'a str),
    /// A resource group (`mrs`, `ci`, …, or `files`, `blobs`) started.
    Start(&'a str),
    /// Listing a group's items: `items` fetched so far.
    Listed { group: &'a str, items: usize },
    /// Per-item work in a group (discussions, pipelines, package files): `done` of `total`.
    Advance {
        group: &'a str,
        done: usize,
        total: usize,
    },
    /// A resource group finished (successfully or not).
    Done(&'a str),
    /// A root is about to pull this many child projects.
    Projects(usize),
    /// A project pull finished.
    ProjectDone,
}

/// Progress callback: (project label, event).
pub type Progress = Arc<dyn Fn(&str, Step<'_>) + Send + Sync>;

/// A callback that ignores every event.
pub fn no_progress() -> Progress {
    Arc::new(|_, _| {})
}

/// Shared state of one project pull.
pub(crate) struct PullContext {
    pub client: Client,
    pub db: Db,
    pub project_id: u64,
    pub options: Options,
    pub root: PathBuf,
    pub label: String,
    pub progress: Progress,
}

impl PullContext {
    fn step(&self, step: Step<'_>) {
        (self.progress)(&self.label, step);
    }
}

/// Pull one project workspace.
pub async fn pull_project(
    client: &Client,
    workspace: &Workspace,
    options: &Options,
    progress: Progress,
) -> ProjectReport {
    let started = Instant::now();
    let requests_before = client.request_count();
    let mut report = ProjectReport {
        project: String::new(),
        dir: workspace.root.clone(),
        groups: Vec::new(),
        requests: 0,
        seconds: 0.0,
        error: None,
        files: None,
    };
    let setup = (|| -> Result<(Store, u64, String)> {
        let store = workspace
            .store()
            .map_err(|e| SyncError::Other(e.to_string()))?;
        let pid = store
            .meta("project_id")?
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| {
                SyncError::Other("workspace has no project_id; re-run `gled init`".into())
            })?;
        let path = store.meta("project_path")?.unwrap_or_default();
        Ok((store, pid, path))
    })();
    let (store, pid, path) = match setup {
        Ok(x) => x,
        Err(e) => {
            report.error = Some(e.to_string());
            progress(&workspace.root.display().to_string(), Step::ProjectDone);
            return report;
        }
    };
    report.project = path.clone();
    let cx = Arc::new(PullContext {
        client: client.clone(),
        db: Db::new(store),
        project_id: pid,
        options: options.clone(),
        root: workspace.root.clone(),
        label: path,
        progress,
    });
    report.groups = groups::run_all(cx.clone()).await;
    cx.step(Step::Start("files"));
    let (files_group, files) = materialize(&cx.db, &workspace.root, workspace.kind, options).await;
    cx.step(Step::Done("files"));
    report.groups.push(files_group);
    report.files = files;
    report.requests = client.request_count() - requests_before;
    report.seconds = started.elapsed().as_secs_f64();
    cx.step(Step::ProjectDone);
    let summary = serde_json::to_string_pretty(&report).unwrap_or_default();
    let logs = workspace.logs_dir();
    if std::fs::create_dir_all(&logs).is_ok() {
        let _ = std::fs::write(logs.join("last-pull.json"), summary);
    }
    report
}

/// Write files from the database (PLAN-0007); a failure is reported as the `files` group.
pub(crate) async fn materialize(
    db: &Db,
    root: &std::path::Path,
    kind: crate::workspace::Kind,
    options: &Options,
) -> (GroupReport, Option<crate::files::FilesReport>) {
    let root = root.to_path_buf();
    let build = crate::doc::build::BuildOptions {
        system_notes: options.render_system_notes,
    };
    let res = db
        .run(move |s| {
            crate::files::materialize(&root, s, kind, build)
                .map_err(|e| SyncError::Other(e.to_string()))
        })
        .await;
    match res {
        Ok(f) => {
            let mut detail = format!(
                "{} written, {} moved, {} removed, {} unchanged",
                f.written, f.moved, f.removed, f.unchanged
            );
            if !f.merged.is_empty() {
                detail.push_str(&format!("; {} merged with local edits", f.merged.len()));
            }
            if !f.conflicted.is_empty() {
                detail.push_str(&format!(
                    " ({} with conflicts, see `gled status`)",
                    f.conflicted.len()
                ));
            }
            if !f.modified.is_empty() {
                detail.push_str(&format!(
                    "; {} need a manual merge (see `gled diff`)",
                    f.modified.len()
                ));
            }
            if !f.invalid.is_empty() {
                detail.push_str(&format!(
                    "; {} invalid file(s) left untouched (see `gled status`)",
                    f.invalid.len()
                ));
            }
            for w in &f.warnings {
                tracing::warn!("{w}");
            }
            (
                GroupReport::ok("files", f.written + f.moved).detail(detail),
                Some(f),
            )
        }
        Err(e) => (GroupReport::failed("files", &e), None),
    }
}

/// `ts - minutes`, as RFC 3339 (GitLab timestamps such as `2026-10-21T21:04:24.608Z`).
pub fn minus_minutes(timestamp: &str, minutes: i64) -> Option<String> {
    let t: jiff::Timestamp = timestamp.parse().ok()?;
    let t = t
        .checked_sub(jiff::SignedDuration::from_mins(minutes))
        .ok()?;
    Some(t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// The calendar day before `timestamp` (UTC), as `YYYY-MM-DD` (events `after` is exclusive by day).
pub fn day_before(timestamp: &str) -> Option<String> {
    let t: jiff::Timestamp = timestamp.parse().ok()?;
    let d = t
        .to_zoned(jiff::tz::TimeZone::UTC)
        .date()
        .yesterday()
        .ok()?;
    Some(d.to_string())
}

/// `now - d` as RFC 3339.
pub fn ago(duration: Duration) -> Option<String> {
    let t = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::try_from(duration).ok()?)
        .ok()?;
    Some(t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// The earlier of two optional RFC 3339 timestamps (a missing one is ignored).
pub fn earlier(left: Option<String>, right: Option<String>) -> Option<String> {
    match (left, right) {
        (Some(a), Some(b)) => {
            if later(Some(a.clone()), Some(b.clone())).as_deref() == Some(a.as_str()) && a != b {
                Some(b)
            } else {
                Some(a)
            }
        }
        (a, None) => a,
        (None, b) => b,
    }
}

/// The later of two optional RFC 3339 timestamps.
pub fn later(left: Option<String>, right: Option<String>) -> Option<String> {
    match (left, right) {
        (Some(a), Some(b)) => {
            let ta: Option<jiff::Timestamp> = a.parse().ok();
            let tb: Option<jiff::Timestamp> = b.parse().ok();
            match (ta, tb) {
                (Some(x), Some(y)) if y > x => Some(b),
                _ => Some(a),
            }
        }
        (a, None) => a,
        (None, b) => b,
    }
}

/// Whether more than `every` has passed since `last` (or it never happened).
pub fn due(last: Option<&str>, every: Duration) -> bool {
    let Some(last) = last.and_then(|l| l.parse::<jiff::Timestamp>().ok()) else {
        return true;
    };
    let Ok(every) = jiff::SignedDuration::try_from(every) else {
        return true;
    };
    last.checked_add(every)
        .map(|t| t <= jiff::Timestamp::now())
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watermark_times_are_computed() {
        assert_eq!(
            minus_minutes("2026-10-21T21:04:24.608Z", 5).as_deref(),
            Some("2026-10-21T20:59:24Z")
        );
        assert_eq!(
            day_before("2026-10-01T00:30:00Z").as_deref(),
            Some("2026-09-30")
        );
        assert_eq!(
            later(
                Some("2026-01-01T00:00:00Z".into()),
                Some("2026-02-01T00:00:00Z".into())
            )
            .as_deref(),
            Some("2026-02-01T00:00:00Z")
        );
        assert_eq!(later(None, Some("x".into())).as_deref(), Some("x"));
        assert!(due(None, Duration::from_secs(60)));
        assert!(due(Some("2000-01-01T00:00:00Z"), Duration::from_secs(60)));
        assert!(!due(
            Some(&jiff::Timestamp::now().to_string()),
            Duration::from_secs(3600)
        ));
    }

    #[test]
    fn only_accepts_known_groups() {
        assert_eq!(parse_only("mrs, ci").unwrap().len(), 2);
        assert!(parse_only("mrs,bogus").is_err());
        assert!(parse_only(" , ").is_err());
    }
}
