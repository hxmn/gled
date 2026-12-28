//! The `hosts-file` credential backend: `<config dir>/hosts.toml`, one table per host, mode 0600.
//!
//! ```toml
//! ["gitlab.example.com"]
//! base_url = "https://gitlab.example.com"
//! token = "glpat-..."
//! ```

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, value};

use super::AuthError;
use crate::config::global::config_dir;
use crate::secret::Secret;

pub fn default_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join("hosts.toml"))
}

fn load(path: &Path) -> Result<DocumentMut, AuthError> {
    match fs::read_to_string(path) {
        Ok(text) => text
            .parse::<DocumentMut>()
            .map_err(|e| AuthError::Other(format!("{}: invalid TOML: {e}", path.display()))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(e) => Err(AuthError::Io(path.to_path_buf(), e)),
    }
}

/// The token for `host`, if the file has one.
pub fn get(path: &Path, host: &str) -> Result<Option<Secret>, AuthError> {
    let doc = load(path)?;
    Ok(doc
        .get(host)
        .and_then(|t| t.get("token"))
        .and_then(Item::as_str)
        .filter(|t| !t.trim().is_empty())
        .map(Secret::new))
}

/// Store the token for `host`, creating the file with mode 0600.
pub fn set(path: &Path, host: &str, base_url: &str, token: &Secret) -> Result<(), AuthError> {
    let mut doc = load(path)?;
    let mut table = Table::new();
    table.insert("base_url", value(base_url));
    table.insert("token", value(token.expose()));
    doc.insert(host, Item::Table(table));
    save(path, &doc)
}

/// Remove `host`; returns whether it was present.
pub fn remove(path: &Path, host: &str) -> Result<bool, AuthError> {
    let mut doc = load(path)?;
    let removed = doc.remove(host).is_some();
    if removed {
        save(path, &doc)?;
    }
    Ok(removed)
}

fn save(path: &Path, document: &DocumentMut) -> Result<(), AuthError> {
    let io_err = |e| AuthError::Io(path.to_path_buf(), e);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| AuthError::Io(dir.to_path_buf(), e))?;
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(io_err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(io_err)?;
    }
    f.write_all(document.to_string().as_bytes()).map_err(io_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_tokens_are_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts.toml");
        assert!(get(&path, "gl.example.com").unwrap().is_none());
        set(
            &path,
            "gl.example.com",
            "https://gl.example.com",
            &Secret::new("t1"),
        )
        .unwrap();
        set(
            &path,
            "localhost:8929",
            "http://localhost:8929",
            &Secret::new("t2"),
        )
        .unwrap();
        assert_eq!(
            get(&path, "gl.example.com").unwrap().unwrap().expose(),
            "t1"
        );
        assert_eq!(
            get(&path, "localhost:8929").unwrap().unwrap().expose(),
            "t2"
        );
        assert!(remove(&path, "gl.example.com").unwrap());
        assert!(get(&path, "gl.example.com").unwrap().is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
