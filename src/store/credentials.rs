//! The `credentials` table (ADR-0003).

use rusqlite::{OptionalExtension, params};

use super::{Result, Store};

/// One row of the credentials table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CredentialRow {
    pub host: String,
    pub base_url: String,
    /// `db`, `keyring`, `hosts-file` or `inherit`.
    pub backend: String,
    /// Only for the `db` backend.
    pub token: Option<String>,
    pub user_id: Option<i64>,
    pub username: Option<String>,
    /// JSON array of scopes, if known.
    pub scopes: Option<String>,
    pub expires_at: Option<String>,
    pub verified_at: Option<String>,
}

impl Store {
    pub fn credentials(&self, host: &str) -> Result<Option<CredentialRow>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT host, base_url, backend, token, user_id, username, scopes, expires_at, verified_at
                 FROM credentials WHERE host = ?1",
                [host],
                |r| {
                    Ok(CredentialRow {
                        host: r.get(0)?,
                        base_url: r.get(1)?,
                        backend: r.get(2)?,
                        token: r.get(3)?,
                        user_id: r.get(4)?,
                        username: r.get(5)?,
                        scopes: r.get(6)?,
                        expires_at: r.get(7)?,
                        verified_at: r.get(8)?,
                    })
                },
            )
            .optional()?)
    }

    /// Insert or replace the backend/token of a host, keeping verification info.
    pub fn set_credentials(
        &self,
        host: &str,
        base_url: &str,
        backend: &str,
        token: Option<&str>,
    ) -> Result<()> {
        self.connection().execute(
            "INSERT INTO credentials (host, base_url, backend, token) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (host) DO UPDATE SET base_url = excluded.base_url,
                 backend = excluded.backend, token = excluded.token",
            params![host, base_url, backend, token],
        )?;
        Ok(())
    }

    /// Clear the stored token (logout); returns whether a token was present.
    pub fn clear_token(&self, host: &str) -> Result<bool> {
        Ok(self.connection().execute(
            "UPDATE credentials SET token = NULL WHERE host = ?1 AND token IS NOT NULL",
            [host],
        )? > 0)
    }

    /// Record what the server said about the token.
    pub fn set_verification(
        &self,
        host: &str,
        user_id: i64,
        username: &str,
        scopes: Option<&str>,
        expires_at: Option<&str>,
        verified_at: &str,
    ) -> Result<()> {
        self.connection().execute(
            "UPDATE credentials SET user_id = ?2, username = ?3, scopes = ?4, expires_at = ?5,
                 verified_at = ?6 WHERE host = ?1",
            params![host, user_id, username, scopes, expires_at, verified_at],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_are_stored_updated_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("db")).unwrap();
        assert!(s.credentials("h").unwrap().is_none());
        s.set_credentials("h", "https://h", "db", Some("tok"))
            .unwrap();
        s.set_verification("h", 1, "root", Some("[\"api\"]"), None, "now")
            .unwrap();
        s.set_credentials("h", "https://h", "db", Some("tok2"))
            .unwrap();
        let row = s.credentials("h").unwrap().unwrap();
        assert_eq!(row.token.as_deref(), Some("tok2"));
        assert_eq!(row.username.as_deref(), Some("root"));
        assert!(s.clear_token("h").unwrap());
        assert!(!s.clear_token("h").unwrap());
    }
}
