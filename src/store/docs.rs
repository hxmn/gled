//! The `docs` index: one row per materialized file (ADR-0006, ADR-0008).

use rusqlite::{OptionalExtension, params};

use super::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocRow {
    /// Relative to the workspace root, `/`-separated.
    pub path: String,
    /// `mr`, `issue`, `wiki`, `labels`, `milestones`.
    pub kind: String,
    pub key: String,
    /// Base model as JSON.
    pub base: String,
    /// blake3 hex of the text last written.
    pub hash: String,
    pub remote_updated_at: Option<String>,
}

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DocRow> {
    Ok(DocRow {
        path: r.get(0)?,
        kind: r.get(1)?,
        key: r.get(2)?,
        base: r.get(3)?,
        hash: r.get(4)?,
        remote_updated_at: r.get(5)?,
    })
}

const COLS: &str = "path, kind, key, base, hash, remote_updated_at";

impl Store {
    pub fn doc_get(&self, kind: &str, key: &str) -> Result<Option<DocRow>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {COLS} FROM docs WHERE kind = ?1 AND key = ?2"),
                params![kind, key],
                row,
            )
            .optional()?)
    }

    pub fn doc_by_path(&self, path: &str) -> Result<Option<DocRow>> {
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT {COLS} FROM docs WHERE path = ?1"),
                [path],
                row,
            )
            .optional()?)
    }

    pub fn doc_all(&self) -> Result<Vec<DocRow>> {
        let mut stmt = self
            .conn()
            .prepare(&format!("SELECT {COLS} FROM docs ORDER BY path"))?;
        let rows = stmt.query_map([], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Insert or replace the row of `(kind, key)` (its path may change).
    pub fn doc_put(&self, d: &DocRow) -> Result<()> {
        self.conn().execute(
            "DELETE FROM docs WHERE (kind = ?1 AND key = ?2) OR path = ?3",
            params![d.kind, d.key, d.path],
        )?;
        self.conn().execute(
            &format!("INSERT INTO docs ({COLS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"),
            params![d.path, d.kind, d.key, d.base, d.hash, d.remote_updated_at],
        )?;
        Ok(())
    }

    pub fn doc_delete(&self, kind: &str, key: &str) -> Result<()> {
        self.conn().execute(
            "DELETE FROM docs WHERE kind = ?1 AND key = ?2",
            params![kind, key],
        )?;
        Ok(())
    }
}
