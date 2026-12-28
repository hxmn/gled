//! The global config file: `$GLED_CONFIG_DIR/config.toml`, else `$XDG_CONFIG_HOME/gled/config.toml`,
//! else `~/.config/gled/config.toml`. Keys are written as dotted TOML keys; comments survive edits.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, Value};

use super::registry::Type;

/// The gled config directory (also holds `hosts.toml`, ADR-0003).
pub fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    env("GLED_CONFIG_DIR")
        .or_else(|| env("XDG_CONFIG_HOME").map(|p| p.join("gled")))
        .or_else(|| env("HOME").map(|p| p.join(".config").join("gled")))
}

#[derive(Debug, thiserror::Error)]
pub enum GlobalError {
    #[error("cannot determine the config directory; set GLED_CONFIG_DIR or HOME")]
    NoConfigDir,
    #[error("{0}: {1}")]
    Io(PathBuf, #[source] io::Error),
    #[error("{0}: invalid TOML: {1}")]
    Parse(PathBuf, #[source] toml_edit::TomlError),
}

/// The global config file (may not exist yet).
pub struct GlobalFile {
    pub path: PathBuf,
    doc: DocumentMut,
}

impl GlobalFile {
    /// Load the file at its default location.
    pub fn load_default() -> Result<Self, GlobalError> {
        let dir = config_dir().ok_or(GlobalError::NoConfigDir)?;
        Self::load(&dir.join("config.toml"))
    }

    pub fn load(path: &Path) -> Result<Self, GlobalError> {
        let doc = match fs::read_to_string(path) {
            Ok(text) => text
                .parse::<DocumentMut>()
                .map_err(|e| GlobalError::Parse(path.to_path_buf(), e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => DocumentMut::new(),
            Err(e) => return Err(GlobalError::Io(path.to_path_buf(), e)),
        };
        Ok(Self {
            path: path.to_path_buf(),
            doc,
        })
    }

    /// All leaf values as dotted keys mapped to their text form.
    pub fn values(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        flatten(self.doc.as_table(), "", &mut out);
        out
    }

    /// Set `key` to a canonical value, using a native TOML type where natural.
    pub fn set(&mut self, key: &str, value: &str, value_type: Type) {
        let mut parts: Vec<&str> = key.split('.').collect();
        let leaf = parts.pop().unwrap_or(key);
        let mut table = self.doc.as_table_mut();
        for part in parts {
            let entry = table.entry(part).or_insert_with(|| {
                let mut t = Table::new();
                t.set_dotted(true);
                Item::Table(t)
            });
            if !entry.is_table() {
                let mut t = Table::new();
                t.set_dotted(true);
                *entry = Item::Table(t);
            }
            table = entry.as_table_mut().expect("just ensured a table");
        }
        let v: Value = match value_type {
            Type::Bool => Value::from(value == "true"),
            Type::Int { .. } => value
                .parse::<i64>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::from(value)),
            _ => Value::from(value),
        };
        table.insert(leaf, Item::Value(v));
    }

    /// Remove `key`; returns whether it was present. Empty parent tables are removed too.
    pub fn unset(&mut self, key: &str) -> bool {
        let parts: Vec<&str> = key.split('.').collect();
        remove_path(self.doc.as_table_mut(), &parts)
    }

    pub fn save(&self) -> Result<(), GlobalError> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(|e| GlobalError::Io(dir.to_path_buf(), e))?;
        }
        fs::write(&self.path, self.doc.to_string())
            .map_err(|e| GlobalError::Io(self.path.clone(), e))
    }
}

fn flatten(table: &Table, prefix: &str, out: &mut BTreeMap<String, String>) {
    for (k, item) in table.iter() {
        let key = if prefix.is_empty() {
            k.to_string()
        } else {
            format!("{prefix}.{k}")
        };
        match item {
            Item::Table(t) => flatten(t, &key, out),
            Item::Value(Value::InlineTable(t)) => {
                let t = t.clone().into_table();
                flatten(&t, &key, out);
            }
            Item::Value(v) => {
                let text = match v {
                    Value::String(s) => s.value().clone(),
                    Value::Boolean(b) => b.value().to_string(),
                    Value::Integer(i) => i.value().to_string(),
                    Value::Float(f) => f.value().to_string(),
                    other => other.to_string().trim().to_string(),
                };
                out.insert(key, text);
            }
            _ => {}
        }
    }
}

fn remove_path(table: &mut Table, parts: &[&str]) -> bool {
    match parts {
        [] => false,
        [leaf] => table.remove(leaf).is_some(),
        [head, rest @ ..] => {
            let Some(child) = table.get_mut(head).and_then(Item::as_table_mut) else {
                return false;
            };
            let removed = remove_path(child, rest);
            if removed && child.is_empty() {
                table.remove(head);
            }
            removed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_keeps_comments_and_uses_dotted_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "# my settings\napi.concurrency = 4 # tuned\n").unwrap();

        let mut f = GlobalFile::load(&path).unwrap();
        f.set("fetch.pipelines.since", "30d", Type::DurationOrAll);
        f.set("fetch.artifacts", "true", Type::Bool);
        f.save().unwrap();

        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my settings"));
        assert!(text.contains("# tuned"));
        assert!(text.contains("fetch.pipelines.since = \"30d\""), "{text}");
        assert!(text.contains("fetch.artifacts = true"), "{text}");

        let f = GlobalFile::load(&path).unwrap();
        let values = f.values();
        assert_eq!(values["api.concurrency"], "4");
        assert_eq!(values["fetch.pipelines.since"], "30d");
        assert_eq!(values["fetch.artifacts"], "true");
    }

    #[test]
    fn reads_regular_tables_and_unsets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[fetch]\nartifacts = true\n[tls]\ninsecure = false\n",
        )
        .unwrap();
        let mut f = GlobalFile::load(&path).unwrap();
        assert_eq!(f.values()["fetch.artifacts"], "true");
        assert!(f.unset("fetch.artifacts"));
        assert!(!f.unset("fetch.artifacts"));
        f.save().unwrap();
        let f = GlobalFile::load(&path).unwrap();
        assert!(!f.values().contains_key("fetch.artifacts"));
        assert_eq!(f.values()["tls.insecure"], "false");
    }

    #[test]
    fn missing_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let f = GlobalFile::load(&dir.path().join("nope.toml")).unwrap();
        assert!(f.values().is_empty());
    }
}
