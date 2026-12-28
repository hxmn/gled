//! Entity metadata tables written by `gled init` (migration 0002).

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::{Result, Store};

/// A row of `projects_index`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedProject {
    pub id: i64,
    pub path_with_namespace: String,
    pub local_dir: String,
    pub archived: bool,
}

fn now() -> String {
    jiff::Timestamp::now().to_string()
}

fn text_at(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

impl Store {
    /// Replace the single `project` row with `raw` (a GitLab project object).
    pub fn set_project(&self, raw: &Value) -> Result<()> {
        let tx = self.connection().unchecked_transaction()?;
        tx.execute("DELETE FROM project", [])?;
        tx.execute(
            "INSERT INTO project (id, path_with_namespace, name, default_branch, web_url, archived,
                 visibility, raw, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                raw.get("id").and_then(Value::as_i64),
                text_at(raw, "path_with_namespace"),
                text_at(raw, "name").unwrap_or_default(),
                text_at(raw, "default_branch"),
                text_at(raw, "web_url"),
                raw.get("archived")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                text_at(raw, "visibility"),
                raw.to_string(),
                now(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The project row as raw JSON.
    pub fn project_raw(&self) -> Result<Option<Value>> {
        let text: Option<String> = self
            .connection()
            .query_row("SELECT raw FROM project LIMIT 1", [], |r| r.get(0))
            .optional()?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    }

    /// Replace the single `group_info` row.
    pub fn set_group(&self, raw: &Value) -> Result<()> {
        let tx = self.connection().unchecked_transaction()?;
        tx.execute("DELETE FROM group_info", [])?;
        tx.execute(
            "INSERT INTO group_info (id, full_path, name, web_url, raw, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                raw.get("id").and_then(Value::as_i64),
                text_at(raw, "full_path"),
                text_at(raw, "name").unwrap_or_default(),
                text_at(raw, "web_url"),
                raw.to_string(),
                now(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Insert or update a project of a group/instance root.
    pub fn index_upsert(&self, raw: &Value, local_dir: &str) -> Result<()> {
        self.connection().execute(
            "INSERT INTO projects_index (id, path_with_namespace, local_dir, archived, raw, synced_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET path_with_namespace = excluded.path_with_namespace,
                 local_dir = excluded.local_dir, archived = excluded.archived,
                 raw = excluded.raw, synced_at = excluded.synced_at",
            params![
                raw.get("id").and_then(Value::as_i64),
                text_at(raw, "path_with_namespace"),
                local_dir,
                raw.get("archived").and_then(Value::as_bool).unwrap_or(false),
                raw.to_string(),
                now(),
            ],
        )?;
        Ok(())
    }

    /// All indexed projects, by path.
    pub fn index_list(&self) -> Result<Vec<IndexedProject>> {
        let mut stmt = self.connection().prepare(
            "SELECT id, path_with_namespace, local_dir, archived FROM projects_index
             ORDER BY path_with_namespace",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(IndexedProject {
                id: r.get(0)?,
                path_with_namespace: r.get(1)?,
                local_dir: r.get(2)?,
                archived: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn project_and_index_are_updated_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        let p =
            json!({"id": 7, "path_with_namespace": "acme/api", "name": "API", "archived": false});
        st.set_project(&p).unwrap();
        st.set_project(&p).unwrap();
        assert_eq!(st.project_raw().unwrap().unwrap()["id"], 7);
        st.index_upsert(&p, "api").unwrap();
        st.index_upsert(&p, "api2").unwrap();
        let idx = st.index_list().unwrap();
        assert_eq!(idx.len(), 1);
        assert_eq!(idx[0].local_dir, "api2");
        st.set_group(&json!({"id": 3, "full_path": "acme", "name": "Acme"}))
            .unwrap();
    }
}
