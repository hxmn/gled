//! Workspaces: directories containing `.gled/` (ADR-0002).

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::store::{Store, StoreError};

pub const GLED_DIR: &str = ".gled";
pub const DB_FILE: &str = "gled.db";

/// What a workspace mirrors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Project,
    Group,
    Instance,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Project => "project",
            Kind::Group => "group",
            Kind::Instance => "instance",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Kind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "project" => Ok(Kind::Project),
            "group" => Ok(Kind::Group),
            "instance" => Ok(Kind::Instance),
            other => Err(format!("unknown workspace kind {other:?}")),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("{0}: {1}")]
    Io(PathBuf, #[source] io::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("{path} is not a gled workspace (no {GLED_DIR}/{DB_FILE})")]
    NotAWorkspace { path: PathBuf },
    #[error("{path} is already a gled workspace")]
    AlreadyExists { path: PathBuf },
    #[error("workspace {path} has an invalid kind: {kind:?}")]
    BadKind { path: PathBuf, kind: Option<String> },
}

pub type Result<T, E = WorkspaceError> = std::result::Result<T, E>;

/// A workspace directory and its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub root: PathBuf,
    pub kind: Kind,
}

impl Workspace {
    pub fn gled_dir(&self) -> PathBuf {
        self.root.join(GLED_DIR)
    }
    pub fn db_path(&self) -> PathBuf {
        db_path(&self.root)
    }
    pub fn backups_dir(&self) -> PathBuf {
        self.gled_dir().join("backups")
    }
    pub fn blobs_dir(&self) -> PathBuf {
        self.gled_dir().join("blobs")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.gled_dir().join("logs")
    }

    /// Open the workspace database (migrating it if needed).
    pub fn store(&self) -> Result<Store> {
        Ok(Store::open(&self.db_path())?)
    }
}

/// The current workspace and the workspaces above it, nearest first.
#[derive(Debug, Clone)]
pub struct Chain {
    pub current: Workspace,
    pub ancestors: Vec<Workspace>,
}

impl Chain {
    /// Current workspace first, then ancestors.
    pub fn iter(&self) -> impl Iterator<Item = &Workspace> {
        std::iter::once(&self.current).chain(self.ancestors.iter())
    }
}

fn db_path(root: &Path) -> PathBuf {
    root.join(GLED_DIR).join(DB_FILE)
}

/// Whether `dir` contains a workspace marker (`.gled/gled.db`).
pub fn is_workspace(dir: &Path) -> bool {
    db_path(dir).is_file()
}

/// Open an existing workspace rooted at `root`.
pub fn open(root: &Path) -> Result<Workspace> {
    if !is_workspace(root) {
        return Err(WorkspaceError::NotAWorkspace {
            path: root.to_path_buf(),
        });
    }
    let store = Store::open(&db_path(root))?;
    let kind = store.meta_get("kind")?;
    let parsed = kind.as_deref().and_then(|k| k.parse().ok());
    match parsed {
        Some(kind) => Ok(Workspace {
            root: root.to_path_buf(),
            kind,
        }),
        None => Err(WorkspaceError::BadKind {
            path: root.to_path_buf(),
            kind,
        }),
    }
}

/// Walk up from `start` and collect the workspace chain. Returns `None` outside any workspace.
pub fn discover(start: &Path) -> Result<Option<Chain>> {
    let mut found = Vec::new();
    for dir in start.ancestors() {
        if is_workspace(dir) {
            found.push(open(dir)?);
        } else if dir.join(GLED_DIR).is_dir() {
            tracing::debug!(
                "ignoring {} without a database",
                dir.join(GLED_DIR).display()
            );
        }
    }
    let mut iter = found.into_iter();
    Ok(iter.next().map(|current| Chain {
        current,
        ancestors: iter.collect(),
    }))
}

/// Create a new workspace at `root` (which may not exist yet).
pub fn create(root: &Path, kind: Kind) -> Result<Workspace> {
    if is_workspace(root) {
        return Err(WorkspaceError::AlreadyExists {
            path: root.to_path_buf(),
        });
    }
    let gled = root.join(GLED_DIR);
    let io_err = |p: &Path| {
        let p = p.to_path_buf();
        move |e| WorkspaceError::Io(p, e)
    };
    fs::create_dir_all(&gled).map_err(io_err(&gled))?;
    set_mode(&gled, 0o700).map_err(io_err(&gled))?;
    let gitignore = gled.join(".gitignore");
    fs::write(
        &gitignore,
        "# gled workspace state (database, token, backups) - never commit\n*\n",
    )
    .map_err(io_err(&gitignore))?;

    let db = db_path(root);
    // Create the file with restrictive permissions before SQLite writes anything into it.
    create_private_file(&db).map_err(io_err(&db))?;
    let store = Store::open(&db)?;
    store.meta_set("kind", kind.as_str())?;
    store.meta_set("created_by", crate::meta::VERSION)?;
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", db.display()));
        if side.exists() {
            set_mode(&side, 0o600).map_err(io_err(&side))?;
        }
    }
    Ok(Workspace {
        root: root.to_path_buf(),
        kind,
    })
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_and_discover_nested() {
        let tmp = tempfile::tempdir().unwrap();
        let group = tmp.path().join("acme");
        let project = group.join("backend/api");
        create(&group, Kind::Group).unwrap();
        create(&project, Kind::Project).unwrap();

        let deep = project.join("mrs/active");
        fs::create_dir_all(&deep).unwrap();
        let chain = discover(&deep).unwrap().unwrap();
        assert_eq!(chain.current.root, project);
        assert_eq!(chain.current.kind, Kind::Project);
        assert_eq!(chain.ancestors.len(), 1);
        assert_eq!(chain.ancestors[0].root, group);
        assert_eq!(chain.ancestors[0].kind, Kind::Group);

        let chain = discover(&group.join("backend")).unwrap().unwrap();
        assert_eq!(chain.current.root, group);
        assert!(chain.ancestors.is_empty());
    }

    #[test]
    fn outside_any_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        // A bare .gled directory without a database is not a workspace.
        fs::create_dir_all(tmp.path().join(".gled")).unwrap();
        assert!(discover(tmp.path()).unwrap().is_none());
    }

    #[test]
    fn refuses_double_create() {
        let tmp = tempfile::tempdir().unwrap();
        create(tmp.path(), Kind::Project).unwrap();
        assert!(matches!(
            create(tmp.path(), Kind::Project),
            Err(WorkspaceError::AlreadyExists { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn private_permissions_and_gitignore() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let ws = create(tmp.path(), Kind::Project).unwrap();
        let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(ws.gled_dir()), 0o700);
        assert_eq!(mode(ws.db_path()), 0o600);
        let gi = fs::read_to_string(ws.gled_dir().join(".gitignore")).unwrap();
        assert!(gi.lines().any(|l| l == "*"));
        assert_eq!(open(tmp.path()).unwrap().kind, Kind::Project);
    }
}
