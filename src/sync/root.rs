//! Group/instance roots and blob downloads (PLAN-0006).

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::JoinSet;

use super::{
    Db, GroupReport, Options, Progress, ProjectReport, PullContext, Result, Step, SyncError,
    pull_project,
};
use crate::api::Client;
use crate::api::endpoints::read as ep;
use crate::api::endpoints::{groups, projects};
use crate::init::{self, ChildOutcome, Filters};
use crate::session::Target;
use crate::store::mirror;
use crate::workspace::{self, Kind, Workspace};

/// Recursive-init filters persisted in the root's `meta.init_filters`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InitFilters {
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub include_archived: bool,
    #[serde(default)]
    pub all_visible: bool,
}

/// Outcome of pulling a group/instance root.
#[derive(Debug, Serialize)]
pub struct RootReport {
    pub root: PathBuf,
    pub kind: Kind,
    pub groups: Vec<GroupReport>,
    pub new_projects: Vec<String>,
    pub gone_projects: Vec<String>,
    pub projects: Vec<ProjectReport>,
}

impl RootReport {
    pub fn failed(&self) -> bool {
        self.groups.iter().any(|g| g.error.is_some())
            || self.projects.iter().any(ProjectReport::failed)
    }
}

/// Download artifact archives / generic package files when enabled.
pub(crate) async fn blobs(cx: &PullContext) -> Result<GroupReport> {
    let blobs_dir = cx.root.join(workspace::GLED_DIR).join("blobs");
    let max = cx.options.max_blob;
    let mut todo: Vec<(String, i64, crate::api::Request, PathBuf, i64)> = Vec::new();
    let mut too_big = 0;
    if cx.options.artifacts {
        let rows: Vec<(i64, String)> = cx
            .db
            .run(|s| {
                let mut st = s.connection().prepare(
                    "SELECT id, raw FROM jobs WHERE artifacts_size > 0 AND erased_at IS NULL ORDER BY id",
                )?;
                let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(r.collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        for (id, raw) in rows {
            let raw: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
            let Some(file) = raw.get("artifacts_file").filter(|f| !f.is_null()) else {
                continue;
            };
            let name = file
                .get("filename")
                .and_then(Value::as_str)
                .unwrap_or("artifacts.zip")
                .replace(['/', '\\'], "_");
            let size = file.get("size").and_then(Value::as_i64).unwrap_or(0);
            if size as u64 > max {
                too_big += 1;
                continue;
            }
            let rel = PathBuf::from("artifacts").join(id.to_string()).join(name);
            todo.push((
                "artifact".into(),
                id,
                ep::job_artifacts_archive(cx.project_id, id),
                rel,
                size,
            ));
        }
    }
    if cx.options.packages {
        let rows: Vec<(i64, i64, String, String, String, i64)> = cx
            .db
            .run(|s| {
                let mut st = s.connection().prepare(
                    "SELECT f.id, p.id, p.name, COALESCE(p.version, ''), f.file_name, COALESCE(f.size, 0)
                     FROM package_files f JOIN packages p ON p.id = f.package_id
                     WHERE p.package_type = 'generic' ORDER BY f.id",
                )?;
                let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
                Ok(r.collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        for (fid, pkg, name, version, file, size) in rows {
            if size as u64 > max {
                too_big += 1;
                continue;
            }
            let rel = PathBuf::from("packages")
                .join(pkg.to_string())
                .join(file.replace(['/', '\\'], "_"));
            todo.push((
                "package_file".into(),
                fid,
                ep::generic_package_file(cx.project_id, &name, &version, &file),
                rel,
                size,
            ));
        }
    }
    let mut downloaded = 0;
    let mut present = 0;
    let mut failures = Vec::new();
    for (kind, id, req, rel, size) in todo {
        let (k, db_kind) = (kind.clone(), kind);
        let existing = cx.db.run(move |s| Ok(s.blob_size(&k, id)?)).await?;
        let dest = blobs_dir.join(&rel);
        if existing == Some(size) && dest.is_file() {
            present += 1;
            continue;
        }
        match cx.client.download(&req, &dest, max).await {
            Ok(n) => {
                downloaded += 1;
                let rel_s = rel.display().to_string();
                cx.db
                    .run(move |s| Ok(s.record_blob(&db_kind, id, &rel_s, n as i64)?))
                    .await?;
            }
            Err(e) => failures.push(format!("{}: {e}", rel.display())),
        }
    }
    if let Some(first) = failures.first() {
        return Err(SyncError::Other(format!(
            "{} downloads failed (first: {first})",
            failures.len()
        )));
    }
    Ok(GroupReport::ok("blobs", downloaded).detail(format!(
        "{downloaded} downloaded, {present} already present, {too_big} over fetch.max_blob_size"
    )))
}

type Writer = fn(&rusqlite::Connection, &[Value]) -> crate::store::Result<()>;

/// Options for one child workspace (its own config chain).
pub type OptionsFor = Arc<dyn Fn(&Workspace) -> Options + Send + Sync>;

/// Pull a group/instance root: its own data, the project index, then every child project.
pub async fn pull_root(
    client: &Client,
    workspace: &Workspace,
    options: &Options,
    options_for: OptionsFor,
    jobs: usize,
    progress: Progress,
) -> Result<RootReport> {
    let store = workspace
        .store()
        .map_err(|e| SyncError::Other(e.to_string()))?;
    let filters: InitFilters = store
        .meta("init_filters")?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let group_id: Option<u64> = store.meta("group_id")?.and_then(|s| s.parse().ok());
    let db = Db::new(store);
    let label = workspace.root.display().to_string();
    let mut reports = Vec::new();

    if let Some(gid) = group_id {
        progress(&label, Step::Phase("group"));
        reports.extend(pull_group(client, &db, gid, options).await);
    } else if options.users_all && options.wants("members") {
        progress(&label, Step::Phase("users"));
        match client.pager(ep::users_all()).all().await {
            Ok(users) => {
                let n = users.len();
                match db
                    .transact(move |c| Ok(mirror::upsert_users(c, &users)?))
                    .await
                {
                    Ok(()) => reports.push(GroupReport::ok("users", n)),
                    Err(e) => reports.push(GroupReport::failed("users", &e)),
                }
            }
            Err(e) => reports.push(GroupReport::failed("users", &e.into())),
        }
    }

    let (files_group, _) = super::materialize(&db, &workspace.root, workspace.kind, options).await;
    reports.push(files_group);

    progress(&label, Step::Phase("projects"));
    let target = Target::from_workspace(workspace)
        .map_err(|e| SyncError::Other(e.to_string()))?
        .ok_or_else(|| SyncError::Other("root workspace has no base_url".into()))?;
    let listed = match group_id {
        Some(gid) => {
            let archived = (!filters.include_archived).then_some(false);
            groups::projects(client, gid, archived).all().await?
        }
        None => {
            let q = projects::ListQuery {
                membership: !filters.all_visible,
                search: None,
                archived: (!filters.include_archived).then_some(false),
                keyset: true,
            };
            projects::list(client, &q).all().await?
        }
    };
    let listed = projects::decode_all(listed)?;
    let prefix = match group_id {
        Some(_) => db.run(|s| Ok(s.meta("group_path")?)).await?,
        None => None,
    };
    let f = Filters::new(&filters.include, &filters.exclude, filters.include_archived)
        .map_err(SyncError::Other)?;
    let planned = init::plan_children(prefix.as_deref(), listed, &f);
    let known: BTreeSet<String> = db
        .run(|s| {
            Ok(s.index_list()?
                .into_iter()
                .map(|p| p.path_with_namespace)
                .collect())
        })
        .await?;
    let listed_paths: BTreeSet<String> = planned
        .children
        .iter()
        .map(|(p, _)| p.project.path_with_namespace.clone())
        .collect();
    let gone: Vec<String> = known.difference(&listed_paths).cloned().collect();
    let outcomes = init::create_children(workspace, &target, &planned);
    let mut new_projects = Vec::new();
    for o in &outcomes {
        match o {
            ChildOutcome::Created { path, .. } => new_projects.push(path.clone()),
            ChildOutcome::Failed { path, error, .. } => reports.push(GroupReport {
                group: "projects",
                items: 0,
                detail: None,
                skipped: None,
                error: Some(format!("cannot initialize {path}: {error}")),
            }),
            ChildOutcome::AlreadyInitialized { .. } => {}
        }
    }

    let children: Vec<PathBuf> = planned
        .children
        .iter()
        .map(|(_, rel)| workspace.root.join(rel))
        .collect();
    progress(&label, Step::Projects(children.len()));
    let mut set = JoinSet::new();
    let mut results = Vec::new();
    for dir in children {
        while set.len() >= jobs.max(1) {
            if let Some(r) = set.join_next().await {
                results.push(r?);
            }
        }
        let client = client.clone();
        let opts_for = options_for.clone();
        let progress = progress.clone();
        set.spawn(async move {
            match workspace::open(&dir) {
                Ok(child) => {
                    let o = opts_for(&child);
                    pull_project(&client, &child, &o, progress).await
                }
                Err(e) => {
                    progress(&dir.display().to_string(), Step::ProjectDone);
                    ProjectReport {
                        project: dir.display().to_string(),
                        dir,
                        groups: vec![],
                        requests: 0,
                        seconds: 0.0,
                        error: Some(e.to_string()),
                        files: None,
                    }
                }
            }
        });
    }
    while let Some(r) = set.join_next().await {
        results.push(r?);
    }
    results.sort_by(|a, b| a.project.cmp(&b.project));
    Ok(RootReport {
        root: workspace.root.clone(),
        kind: workspace.kind,
        groups: reports,
        new_projects,
        gone_projects: gone,
        projects: results,
    })
}

async fn pull_group(
    client: &Client,
    db: &Db,
    group_id: u64,
    options: &Options,
) -> Vec<GroupReport> {
    let mut out = Vec::new();
    match groups::get(client, &group_id.to_string()).await {
        Ok(g) => {
            let raw = g.raw;
            if let Err(e) = db.run(move |s| Ok(s.set_group(&raw)?)).await {
                out.push(GroupReport::failed("group", &e));
            }
        }
        Err(e) => out.push(GroupReport::failed("group", &e.into())),
    }
    let jobs: [(&'static str, crate::api::Request, Writer); 3] = [
        ("labels", ep::group_labels(group_id), mirror::replace_labels),
        (
            "milestones",
            ep::group_milestones(group_id),
            mirror::replace_milestones,
        ),
        (
            "members",
            ep::group_members_all(group_id),
            mirror::replace_members,
        ),
    ];
    for (name, req, write) in jobs {
        if !options.wants(name) {
            continue;
        }
        match client.pager(req).all().await {
            Ok(items) => {
                let n = items.len();
                match db.transact(move |c| Ok(write(c, &items)?)).await {
                    Ok(()) => out.push(GroupReport::ok(name, n)),
                    Err(e) => out.push(GroupReport::failed(name, &e)),
                }
            }
            Err(e) => out.push(GroupReport::failed(name, &e.into())),
        }
    }
    // Epics are Premium, so GitLab CE answers 403 or 404 (ADR-0004).
    match client.pager(ep::group_epics(group_id)).all().await {
        Ok(items) => {
            let n = items.len();
            let r = db
                .transact(move |c| {
                    mirror::replace_epics(c, &items)?;
                    Ok(())
                })
                .await;
            let _ = db.run(|s| Ok(s.set_feature("epics", true)?)).await;
            out.push(match r {
                Ok(()) => GroupReport::ok("epics", n),
                Err(e) => GroupReport::failed("epics", &e),
            });
        }
        Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404)) => {
            let _ = db.run(|s| Ok(s.set_feature("epics", false)?)).await;
            out.push(GroupReport::skipped(
                "epics",
                "not available on this instance/license",
            ));
        }
        Err(e) => out.push(GroupReport::failed("epics", &e.into())),
    }
    out
}
