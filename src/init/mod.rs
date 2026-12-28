//! Creating workspaces for a project, a group (recursive) or the instance (PLAN-0005).
//!
//! The CLI layer gathers inputs (flags or prompts); everything here is non-interactive.

use std::path::{Component, Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::Serialize;

use crate::api::endpoints::groups::GroupWithRaw;
use crate::api::endpoints::projects::ProjectWithRaw;
use crate::auth::{self, Backend};
use crate::secret::Secret;
use crate::session::Target;
use crate::workspace::{self, Kind, Workspace};

/// Include/exclude filters for recursive init.
#[derive(Debug, Default)]
pub struct Filters {
    include: Option<GlobSet>,
    exclude: Option<GlobSet>,
    pub include_archived: bool,
}

fn globset(patterns: &[String]) -> Result<Option<GlobSet>, String> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(Glob::new(p).map_err(|e| format!("invalid glob {p:?}: {e}"))?);
    }
    b.build().map(Some).map_err(|e| e.to_string())
}

impl Filters {
    pub fn new(
        include: &[String],
        exclude: &[String],
        include_archived: bool,
    ) -> Result<Self, String> {
        Ok(Self {
            include: globset(include)?,
            exclude: globset(exclude)?,
            include_archived,
        })
    }

    /// `Err(reason)` if the project is filtered out.
    pub fn check(&self, path: &str, archived: bool) -> Result<(), &'static str> {
        if archived && !self.include_archived {
            return Err("archived (use --include-archived)");
        }
        if let Some(ex) = &self.exclude
            && ex.is_match(path)
        {
            return Err("excluded by --exclude");
        }
        if let Some(inc) = &self.include
            && !inc.is_match(path)
        {
            return Err("not matched by --include");
        }
        Ok(())
    }
}

/// Directory of a project relative to the root: below `root_prefix` (a group's full path) or the
/// full path for an instance root.
pub fn child_dir(root_prefix: Option<&str>, full_path: &str) -> Result<PathBuf, String> {
    let rel = match root_prefix {
        Some(prefix) => full_path
            .strip_prefix(prefix)
            .and_then(|r| r.strip_prefix('/'))
            .ok_or_else(|| format!("{full_path} is not inside {prefix}"))?,
        None => full_path,
    };
    let p = PathBuf::from(rel);
    let ok = !rel.is_empty()
        && p.components().all(|c| matches!(c, Component::Normal(_)))
        && !rel
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..");
    if ok {
        Ok(p)
    } else {
        Err(format!("unsafe project path {full_path:?}"))
    }
}

/// Projects to create below a root, and the ones filtered out.
#[derive(Debug, Default)]
pub struct Planned {
    pub children: Vec<(ProjectWithRaw, PathBuf)>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

pub fn plan_children(
    root_prefix: Option<&str>,
    projects: Vec<ProjectWithRaw>,
    filters: &Filters,
) -> Planned {
    let mut planned = Planned::default();
    for p in projects {
        let path = p.project.path_with_namespace.clone();
        if let Err(reason) = filters.check(&path, p.project.archived) {
            planned.skipped.push(Skipped {
                path,
                reason: reason.into(),
            });
            continue;
        }
        match child_dir(root_prefix, &path) {
            Ok(dir) => planned.children.push((p, dir)),
            Err(reason) => planned.skipped.push(Skipped { path, reason }),
        }
    }
    planned.children.sort_by(|a, b| a.1.cmp(&b.1));
    planned
}

/// What the root workspace mirrors.
pub enum Entity {
    Project(ProjectWithRaw),
    Group(GroupWithRaw),
    Instance,
}

impl Entity {
    pub fn kind(&self) -> Kind {
        match self {
            Entity::Project(_) => Kind::Project,
            Entity::Group(_) => Kind::Group,
            Entity::Instance => Kind::Instance,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InitError {
    #[error(transparent)]
    Workspace(#[from] workspace::WorkspaceError),
    #[error(transparent)]
    Store(#[from] crate::store::StoreError),
    #[error(transparent)]
    Auth(#[from] auth::AuthError),
    #[error("{0}")]
    Other(String),
}

impl From<anyhow::Error> for InitError {
    fn from(error: anyhow::Error) -> Self {
        InitError::Other(format!("{error:#}"))
    }
}

/// Create the root workspace at `dir` and store credentials and entity metadata. On failure the
/// partially created `.gled/` is removed again.
pub fn create_root(
    dir: &Path,
    target: &Target,
    entity: &Entity,
    backend: Backend,
    token: &Secret,
) -> Result<Workspace, InitError> {
    let ws = workspace::create(dir, entity.kind())?;
    let res = (|| -> Result<(), InitError> {
        target.save_to(&ws)?;
        let store = ws.store()?;
        match entity {
            Entity::Project(p) => {
                store.set_meta("project_id", &p.project.id.to_string())?;
                store.set_meta("project_path", &p.project.path_with_namespace)?;
                store.set_project(&p.raw)?;
            }
            Entity::Group(g) => {
                store.set_meta("group_id", &g.group.id.to_string())?;
                store.set_meta("group_path", &g.group.full_path)?;
                store.set_group(&g.raw)?;
            }
            Entity::Instance => {}
        }
        auth::save(
            Some(&ws),
            &target.host,
            target.display_url(),
            backend,
            Some(token),
        )?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(ws.gled_dir());
        return Err(e);
    }
    Ok(ws)
}

/// Outcome per child project.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum ChildOutcome {
    Created {
        path: String,
        dir: PathBuf,
    },
    AlreadyInitialized {
        path: String,
        dir: PathBuf,
    },
    Failed {
        path: String,
        dir: PathBuf,
        error: String,
    },
}

/// Create the child project workspaces of a group/instance root (credentials: `inherit`).
pub fn create_children(root: &Workspace, target: &Target, planned: &Planned) -> Vec<ChildOutcome> {
    let mut out = Vec::new();
    for (p, rel) in &planned.children {
        let dir = root.root.join(rel);
        let path = p.project.path_with_namespace.clone();
        let outcome = match create_child(root, target, p, rel, &dir) {
            Ok(true) => ChildOutcome::Created {
                path,
                dir: rel.clone(),
            },
            Ok(false) => ChildOutcome::AlreadyInitialized {
                path,
                dir: rel.clone(),
            },
            Err(e) => ChildOutcome::Failed {
                path,
                dir: rel.clone(),
                error: e.to_string(),
            },
        };
        out.push(outcome);
    }
    out
}

fn create_child(
    root: &Workspace,
    target: &Target,
    project: &ProjectWithRaw,
    relative: &Path,
    dir: &Path,
) -> Result<bool, InitError> {
    let rel_str = relative.to_string_lossy().replace('\\', "/");
    if workspace::is_workspace(dir) {
        let existing = workspace::open(dir)?;
        let id = existing.store()?.meta("project_id")?;
        if existing.kind == Kind::Project && id.as_deref() == Some(&project.project.id.to_string())
        {
            root.store()?.index_upsert(&project.raw, &rel_str)?;
            return Ok(false);
        }
        return Err(InitError::Other(format!(
            "{} is already a workspace for something else",
            dir.display()
        )));
    }
    let ws = workspace::create(dir, Kind::Project)?;
    let res = (|| -> Result<(), InitError> {
        target.save_to(&ws)?;
        let store = ws.store()?;
        store.set_meta("project_id", &project.project.id.to_string())?;
        store.set_meta("project_path", &project.project.path_with_namespace)?;
        store.set_project(&project.raw)?;
        auth::save(
            Some(&ws),
            &target.host,
            target.display_url(),
            Backend::Inherit,
            None,
        )?;
        root.store()?.index_upsert(&project.raw, &rel_str)?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(ws.gled_dir());
        return Err(e);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::Project;
    use serde_json::json;

    fn project(id: u64, path: &str, archived: bool) -> ProjectWithRaw {
        let raw =
            json!({"id": id, "path_with_namespace": path, "archived": archived, "name": path});
        ProjectWithRaw {
            project: serde_json::from_value::<Project>(raw.clone()).unwrap(),
            raw,
        }
    }

    #[test]
    fn child_dirs_stay_inside_the_root() {
        assert_eq!(
            child_dir(Some("acme"), "acme/backend/api").unwrap(),
            PathBuf::from("backend/api")
        );
        assert_eq!(
            child_dir(None, "acme/backend/api").unwrap(),
            PathBuf::from("acme/backend/api")
        );
        assert!(child_dir(Some("acme"), "other/x").is_err());
        assert!(child_dir(Some("acme"), "acmex/x").is_err());
        assert!(child_dir(None, "a/../b").is_err());
        assert!(child_dir(None, "/abs").is_err());
        assert!(child_dir(Some("acme"), "acme/").is_err());
    }

    #[test]
    fn filters_decide_which_children_are_planned() {
        let f = Filters::new(&["acme/backend/**".into()], &["**/legacy-*".into()], false).unwrap();
        let planned = plan_children(
            Some("acme"),
            vec![
                project(1, "acme/backend/api", false),
                project(2, "acme/backend/legacy-auth", false),
                project(3, "acme/web", false),
                project(4, "acme/backend/old", true),
            ],
            &f,
        );
        let dirs: Vec<_> = planned.children.iter().map(|(_, d)| d.clone()).collect();
        assert_eq!(dirs, [PathBuf::from("backend/api")]);
        let reasons: Vec<_> = planned.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert_eq!(
            reasons,
            [
                "excluded by --exclude",
                "not matched by --include",
                "archived (use --include-archived)"
            ]
        );
        assert!(Filters::new(&["[".into()], &[], false).is_err());
    }
}
