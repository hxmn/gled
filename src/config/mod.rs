//! Configuration resolution (PLAN-0001 §3.4).
//!
//! Highest priority first: command-line flag (applied by the caller), `GLED_<KEY>` environment
//! variable, current workspace, ancestor workspaces, global file, registry default.

pub mod global;
pub mod registry;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::store::StoreError;
use crate::workspace::Chain;
use global::{GlobalError, GlobalFile};
use registry::{ConfigKey, KEYS};

/// Where a resolved value came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Source {
    Env { var: String },
    Workspace { path: PathBuf },
    Ancestor { path: PathBuf },
    Global { path: PathBuf },
    Default,
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Env { var } => write!(f, "env {var}"),
            Source::Workspace { .. } => f.write_str("workspace"),
            Source::Ancestor { path } => write!(f, "inherited from {}", path.display()),
            Source::Global { path } => write!(f, "global {}", path.display()),
            Source::Default => f.write_str("default"),
        }
    }
}

/// The effective value of one key.
#[derive(Debug, Clone, Serialize)]
pub struct Resolved {
    pub key: &'static str,
    pub value: Option<String>,
    pub source: Source,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Global(#[from] GlobalError),
    #[error("{var}: invalid value for {key}: {message}")]
    BadEnv {
        var: String,
        key: &'static str,
        message: String,
    },
}

/// One layer of values, in priority order.
#[derive(Debug, Clone)]
pub struct Layer {
    pub source: Source,
    pub values: BTreeMap<String, String>,
}

/// Effective configuration for a command run.
#[derive(Debug, Clone)]
pub struct Config {
    resolved: BTreeMap<&'static str, Resolved>,
}

impl Config {
    /// Load from the environment, the workspace chain (if any) and the global file.
    pub fn load(chain: Option<&Chain>) -> Result<Self, ConfigError> {
        let mut layers = env_layers(|k| std::env::var(k).ok())?;
        if let Some(chain) = chain {
            for (i, ws) in chain.iter().enumerate() {
                let store = crate::store::Store::open(&ws.db_path())?;
                let values = store.config_values()?.into_iter().collect();
                let source = if i == 0 {
                    Source::Workspace {
                        path: ws.root.clone(),
                    }
                } else {
                    Source::Ancestor {
                        path: ws.root.clone(),
                    }
                };
                layers.push(Layer { source, values });
            }
        }
        match GlobalFile::load_default() {
            Ok(file) => layers.push(Layer {
                source: Source::Global {
                    path: file.path.clone(),
                },
                values: file.values(),
            }),
            Err(GlobalError::NoConfigDir) => {}
            Err(e) => return Err(e.into()),
        }
        Ok(Self::from_layers(&layers))
    }

    /// Resolve every registered key against `layers` (highest priority first). Values that do not
    /// validate (e.g. hand-edited files) are skipped with a warning.
    pub fn from_layers(layers: &[Layer]) -> Self {
        let mut resolved = BTreeMap::new();
        for def in KEYS {
            let mut found = None;
            for layer in layers {
                if let Some(raw) = layer.values.get(def.name) {
                    let cwd = source_dir(&layer.source);
                    match registry::validate(def, raw, &cwd) {
                        Ok(v) => {
                            found = Some((v, layer.source.clone()));
                            break;
                        }
                        Err(e) => tracing::warn!(
                            "ignoring invalid {} = {raw:?} from {}: {e}",
                            def.name,
                            layer.source
                        ),
                    }
                }
            }
            let (value, source) = match found {
                Some((v, s)) => (Some(v), s),
                None => (def.default.map(str::to_string), Source::Default),
            };
            resolved.insert(
                def.name,
                Resolved {
                    key: def.name,
                    value,
                    source,
                },
            );
        }
        for layer in layers {
            for key in layer.values.keys() {
                if registry::get(key).is_none() {
                    tracing::warn!("ignoring unknown config key {key:?} from {}", layer.source);
                }
            }
        }
        Self { resolved }
    }

    pub fn get(&self, key: &str) -> Option<&Resolved> {
        self.resolved.get(key)
    }

    /// All keys in name order.
    pub fn all(&self) -> impl Iterator<Item = &Resolved> {
        self.resolved.values()
    }

    fn raw(&self, key: &str) -> Option<&str> {
        debug_assert!(
            registry::get(key).is_some(),
            "unregistered config key {key}"
        );
        self.resolved.get(key).and_then(|r| r.value.as_deref())
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.raw(key)
    }

    pub fn bool(&self, key: &str) -> bool {
        self.raw(key)
            .and_then(registry::parse_bool)
            .unwrap_or(false)
    }

    pub fn int(&self, key: &str) -> i64 {
        self.raw(key).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    pub fn duration(&self, key: &str) -> Option<Duration> {
        self.raw(key).and_then(|v| registry::parse_duration(v).ok())
    }

    pub fn size(&self, key: &str) -> Option<u64> {
        self.raw(key).and_then(|v| registry::parse_size(v).ok())
    }

    pub fn path(&self, key: &str) -> Option<PathBuf> {
        self.raw(key).map(PathBuf::from)
    }
}

fn source_dir(source: &Source) -> PathBuf {
    match source {
        Source::Workspace { path } | Source::Ancestor { path } => path.clone(),
        _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
    }
}

/// Build one layer per `GLED_<KEY>` variable that is set (so each reports its variable as the
/// source). Invalid values are errors: the user set them for this run.
pub fn env_layers(get: impl Fn(&str) -> Option<String>) -> Result<Vec<Layer>, ConfigError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let mut layers = Vec::new();
    for def in KEYS {
        let var = def.env_var();
        if let Some(raw) = get(&var).filter(|v| !v.is_empty()) {
            let v = registry::validate(def, &raw, &cwd).map_err(|message| ConfigError::BadEnv {
                var: var.clone(),
                key: def.name,
                message,
            })?;
            layers.push(Layer {
                source: Source::Env { var },
                values: BTreeMap::from([(def.name.to_string(), v)]),
            });
        }
    }
    Ok(layers)
}

/// Validate `raw` for setting `key`, returning the definition and canonical value.
pub fn validate_for_set(
    key: &str,
    raw: &str,
    current_dir: &Path,
) -> Result<(&'static ConfigKey, String), String> {
    let def = registry::get(key).ok_or_else(|| match registry::suggest(key) {
        Some(s) => format!("unknown config key {key:?}; did you mean {s:?}?"),
        None => format!("unknown config key {key:?}; see `gled config list --all`"),
    })?;
    let value = registry::validate(def, raw, current_dir).map_err(|e| format!("{key}: {e}"))?;
    Ok((def, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(source: Source, pairs: &[(&str, &str)]) -> Layer {
        Layer {
            source,
            values: pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn nearest_layer_wins() {
        let ws = Source::Workspace {
            path: "/w/acme/api".into(),
        };
        let anc = Source::Ancestor {
            path: "/w/acme".into(),
        };
        let glob = Source::Global {
            path: "/home/u/.config/gled/config.toml".into(),
        };
        let env = Source::Env {
            var: "GLED_API_CONCURRENCY".into(),
        };
        let layers = vec![
            layer(env.clone(), &[("api.concurrency", "2")]),
            layer(
                ws.clone(),
                &[("api.concurrency", "3"), ("fetch.artifacts", "true")],
            ),
            layer(
                anc.clone(),
                &[("fetch.artifacts", "false"), ("fetch.packages", "true")],
            ),
            layer(
                glob.clone(),
                &[("fetch.packages", "false"), ("tls.insecure", "true")],
            ),
        ];
        let cfg = Config::from_layers(&layers);
        assert_eq!(cfg.int("api.concurrency"), 2);
        assert_eq!(cfg.get("api.concurrency").unwrap().source, env);
        assert!(cfg.bool("fetch.artifacts"));
        assert_eq!(cfg.get("fetch.artifacts").unwrap().source, ws);
        assert!(cfg.bool("fetch.packages"));
        assert_eq!(cfg.get("fetch.packages").unwrap().source, anc);
        assert!(cfg.bool("tls.insecure"));
        assert_eq!(cfg.get("tls.insecure").unwrap().source, glob);
        assert_eq!(
            cfg.duration("fetch.pipelines.since"),
            Some(Duration::from_secs(90 * 86400))
        );
        assert_eq!(
            cfg.get("fetch.pipelines.since").unwrap().source,
            Source::Default
        );
        assert_eq!(cfg.size("fetch.max_blob_size"), Some(100 * 1024 * 1024));
        assert_eq!(cfg.path("repo.path"), None);
    }

    #[test]
    fn invalid_stored_value_falls_through() {
        let ws = Source::Workspace { path: "/w".into() };
        let glob = Source::Global {
            path: "/g.toml".into(),
        };
        let cfg = Config::from_layers(&[
            layer(ws, &[("api.concurrency", "lots")]),
            layer(glob.clone(), &[("api.concurrency", "5")]),
        ]);
        assert_eq!(cfg.int("api.concurrency"), 5);
        assert_eq!(cfg.get("api.concurrency").unwrap().source, glob);
    }

    #[test]
    fn invalid_environment_value_is_rejected() {
        let ok = env_layers(|k| (k == "GLED_FETCH_ARTIFACTS").then(|| "yes".to_string())).unwrap();
        assert_eq!(ok.len(), 1);
        assert_eq!(ok[0].values["fetch.artifacts"], "true");
        assert_eq!(
            ok[0].source,
            Source::Env {
                var: "GLED_FETCH_ARTIFACTS".into()
            }
        );
        let bad = env_layers(|k| (k == "GLED_API_CONCURRENCY").then(|| "many".to_string()));
        assert!(matches!(bad, Err(ConfigError::BadEnv { .. })));
    }

    #[test]
    fn unknown_key_suggests_a_similar_one() {
        let err = validate_for_set("fetch.artifact", "true", Path::new("/")).unwrap_err();
        assert!(err.contains("fetch.artifacts"), "{err}");
    }
}
