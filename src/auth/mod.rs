//! Credential storage and resolution (ADR-0003).

pub mod glab;
pub mod hosts;
pub mod keyring;

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::Serialize;

use crate::secret::Secret;
use crate::store::StoreError;
use crate::workspace::{Chain, Workspace, WorkspaceError};

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Workspace(#[from] WorkspaceError),
    #[error("{0}: {1}")]
    Io(PathBuf, #[source] std::io::Error),
    #[error("OS keyring: {0}")]
    Keyring(String),
    #[error("cannot determine the config directory for hosts.toml; set GLED_CONFIG_DIR or HOME")]
    NoConfigDir,
    #[error("{0}")]
    Other(String),
}

/// Where a workspace keeps its token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    /// The workspace database (default).
    Db,
    /// The OS keyring.
    Keyring,
    /// `~/.config/gled/hosts.toml`, shared by all workspaces.
    HostsFile,
    /// Use the token of an ancestor (group/instance) workspace.
    #[value(skip)]
    Inherit,
}

impl Backend {
    pub fn as_str(self) -> &'static str {
        match self {
            Backend::Db => "db",
            Backend::Keyring => "keyring",
            Backend::HostsFile => "hosts-file",
            Backend::Inherit => "inherit",
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Backend {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "db" => Ok(Backend::Db),
            "keyring" => Ok(Backend::Keyring),
            "hosts-file" => Ok(Backend::HostsFile),
            "inherit" => Ok(Backend::Inherit),
            other => Err(format!("unknown credential backend {other:?}")),
        }
    }
}

/// Where a resolved token came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum CredSource {
    Env { var: String },
    Db { workspace: PathBuf },
    Keyring { host: String },
    HostsFile { path: PathBuf },
}

impl fmt::Display for CredSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CredSource::Env { var } => write!(f, "environment variable {var}"),
            CredSource::Db { workspace } => {
                write!(f, "workspace database ({})", workspace.display())
            }
            CredSource::Keyring { host } => write!(f, "OS keyring (gled/{host})"),
            CredSource::HostsFile { path } => write!(f, "hosts file ({})", path.display()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Credential {
    pub token: Secret,
    pub source: CredSource,
}

/// Look up the token for `host`: `GLED_TOKEN`, `GITLAB_TOKEN`, the workspace chain (nearest
/// first, following `inherit`), then the hosts file.
pub fn resolve(
    chain: Option<&Chain>,
    host: &str,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<Credential>, AuthError> {
    for var in ["GLED_TOKEN", "GITLAB_TOKEN"] {
        if let Some(t) = env(var).filter(|t| !t.trim().is_empty()) {
            return Ok(Some(Credential {
                token: Secret::new(t.trim()),
                source: CredSource::Env { var: var.into() },
            }));
        }
    }
    if let Some(chain) = chain {
        for ws in chain.iter() {
            if let Some(cred) = from_workspace(ws, host)? {
                return Ok(Some(cred));
            }
        }
    }
    if let Some(path) = hosts::default_path()
        && let Some(token) = hosts::get(&path, host)?
    {
        return Ok(Some(Credential {
            token,
            source: CredSource::HostsFile { path },
        }));
    }
    Ok(None)
}

fn from_workspace(ws: &Workspace, host: &str) -> Result<Option<Credential>, AuthError> {
    let store = ws.store()?;
    let Some(row) = store.cred_get(host)? else {
        return Ok(None);
    };
    let backend: Backend = row.backend.parse().map_err(AuthError::Other)?;
    Ok(match backend {
        Backend::Db => row
            .token
            .filter(|t| !t.trim().is_empty())
            .map(|t| Credential {
                token: Secret::new(t),
                source: CredSource::Db {
                    workspace: ws.root.clone(),
                },
            }),
        Backend::Keyring => keyring::get(host)?.map(|token| Credential {
            token,
            source: CredSource::Keyring { host: host.into() },
        }),
        Backend::HostsFile => {
            let path = hosts::default_path().ok_or(AuthError::NoConfigDir)?;
            hosts::get(&path, host)?.map(|token| Credential {
                token,
                source: CredSource::HostsFile { path },
            })
        }
        Backend::Inherit => None,
    })
}

/// Save `token` for `host` with `backend`, recording the choice in the workspace (if any).
/// Without a workspace only `keyring` and `hosts-file` are possible.
pub fn save(
    ws: Option<&Workspace>,
    host: &str,
    base_url: &str,
    backend: Backend,
    token: Option<&Secret>,
) -> Result<(), AuthError> {
    match backend {
        Backend::Keyring => keyring::set(host, require(token)?)?,
        Backend::HostsFile => {
            let path = hosts::default_path().ok_or(AuthError::NoConfigDir)?;
            hosts::set(&path, host, base_url, require(token)?)?;
        }
        Backend::Db | Backend::Inherit => {}
    }
    match (ws, backend) {
        (Some(ws), _) => {
            let db_token = (backend == Backend::Db)
                .then(|| require(token).map(|t| t.expose().to_string()))
                .transpose()?;
            ws.store()?
                .cred_set(host, base_url, backend.as_str(), db_token.as_deref())?;
        }
        (None, Backend::Db | Backend::Inherit) => {
            return Err(AuthError::Other(format!(
                "the {backend} backend needs a workspace; use --store hosts-file or keyring outside one"
            )));
        }
        (None, _) => {}
    }
    Ok(())
}

fn require(token: Option<&Secret>) -> Result<&Secret, AuthError> {
    token
        .filter(|t| !t.is_empty())
        .ok_or_else(|| AuthError::Other("no token given".into()))
}

/// Remove the stored token for `host` from wherever the workspace (or hosts file) keeps it.
/// Returns a description of what was removed, if anything.
pub fn forget(ws: Option<&Workspace>, host: &str) -> Result<Option<String>, AuthError> {
    if let Some(ws) = ws {
        let store = ws.store()?;
        if let Some(row) = store.cred_get(host)? {
            let backend: Backend = row.backend.parse().map_err(AuthError::Other)?;
            return Ok(match backend {
                Backend::Db => store
                    .cred_clear_token(host)?
                    .then(|| format!("workspace database ({})", ws.root.display())),
                Backend::Keyring => keyring::delete(host)?.then(|| "OS keyring".to_string()),
                Backend::HostsFile => {
                    let path = hosts::default_path().ok_or(AuthError::NoConfigDir)?;
                    hosts::remove(&path, host)?.then(|| path.display().to_string())
                }
                Backend::Inherit => None,
            });
        }
    }
    let path = hosts::default_path().ok_or(AuthError::NoConfigDir)?;
    Ok(hosts::remove(&path, host)?.then(|| path.display().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{self, Kind};

    /// The hosts file lives under GLED_CONFIG_DIR; tests that touch it run serially via this lock.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn precedence_env_workspace_inherit_hosts() {
        let _g = ENV_LOCK.lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        // SAFETY: tests touching the environment hold ENV_LOCK.
        unsafe { std::env::set_var("GLED_CONFIG_DIR", tmp.path().join("cfg")) };
        let group = workspace::create(&tmp.path().join("g"), Kind::Group).unwrap();
        let proj = workspace::create(&tmp.path().join("g/p"), Kind::Project).unwrap();
        let chain = workspace::discover(&proj.root).unwrap().unwrap();
        let host = "gl.example.com";

        assert!(resolve(Some(&chain), host, no_env).unwrap().is_none());

        // hosts file is the last resort
        save(
            None,
            host,
            "https://gl.example.com",
            Backend::HostsFile,
            Some(&Secret::new("h")),
        )
        .unwrap();
        let c = resolve(Some(&chain), host, no_env).unwrap().unwrap();
        assert_eq!(c.token.expose(), "h");
        assert!(matches!(c.source, CredSource::HostsFile { .. }));

        // group db token, child inherits
        save(
            Some(&group),
            host,
            "https://gl.example.com",
            Backend::Db,
            Some(&Secret::new("g")),
        )
        .unwrap();
        save(
            Some(&proj),
            host,
            "https://gl.example.com",
            Backend::Inherit,
            None,
        )
        .unwrap();
        let c = resolve(Some(&chain), host, no_env).unwrap().unwrap();
        assert_eq!(c.token.expose(), "g");
        assert_eq!(
            c.source,
            CredSource::Db {
                workspace: group.root.clone()
            }
        );

        // project db token wins over the ancestor
        save(
            Some(&proj),
            host,
            "https://gl.example.com",
            Backend::Db,
            Some(&Secret::new("p")),
        )
        .unwrap();
        assert_eq!(
            resolve(Some(&chain), host, no_env)
                .unwrap()
                .unwrap()
                .token
                .expose(),
            "p"
        );

        // env wins over everything; GLED_TOKEN over GITLAB_TOKEN
        let env = |k: &str| match k {
            "GLED_TOKEN" => Some("e1".to_string()),
            "GITLAB_TOKEN" => Some("e2".to_string()),
            _ => None,
        };
        assert_eq!(
            resolve(Some(&chain), host, env)
                .unwrap()
                .unwrap()
                .token
                .expose(),
            "e1"
        );
        let env2 = |k: &str| (k == "GITLAB_TOKEN").then(|| "e2".to_string());
        assert_eq!(
            resolve(Some(&chain), host, env2)
                .unwrap()
                .unwrap()
                .token
                .expose(),
            "e2"
        );

        // logout of the project falls back to the group
        assert!(forget(Some(&proj), host).unwrap().is_some());
        assert_eq!(
            resolve(Some(&chain), host, no_env)
                .unwrap()
                .unwrap()
                .token
                .expose(),
            "g"
        );

        // db backend without a workspace is refused
        assert!(
            save(
                None,
                host,
                "https://x",
                Backend::Db,
                Some(&Secret::new("t"))
            )
            .is_err()
        );
        unsafe { std::env::remove_var("GLED_CONFIG_DIR") };
    }
}
