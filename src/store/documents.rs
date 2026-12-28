//! The `docs` index: one row per materialized file (ADR-0006, ADR-0008).

use rusqlite::{OptionalExtension, params};

use super::{Result, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentRow {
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

fn row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentRow> {
    Ok(DocumentRow {
        path: row.get(0)?,
        kind: row.get(1)?,
        key: row.get(2)?,
        base: row.get(3)?,
        hash: row.get(4)?,
        remote_updated_at: row.get(5)?,
    })
}

const COLUMNS: &str = "path, kind, key, base, hash, remote_updated_at";

impl Store {
    pub fn document(&self, kind: &str, key: &str) -> Result<Option<DocumentRow>> {
        Ok(self
            .connection()
            .query_row(
                &format!("SELECT {COLUMNS} FROM docs WHERE kind = ?1 AND key = ?2"),
                params![kind, key],
                row,
            )
            .optional()?)
    }

    pub fn document_by_path(&self, path: &str) -> Result<Option<DocumentRow>> {
        Ok(self
            .connection()
            .query_row(
                &format!("SELECT {COLUMNS} FROM docs WHERE path = ?1"),
                [path],
                row,
            )
            .optional()?)
    }

    pub fn documents(&self) -> Result<Vec<DocumentRow>> {
        let mut stmt = self
            .connection()
            .prepare(&format!("SELECT {COLUMNS} FROM docs ORDER BY path"))?;
        let rows = stmt.query_map([], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Insert or replace the row of `(kind, key)` (its path may change).
    pub fn put_document(&self, row: &DocumentRow) -> Result<()> {
        self.connection().execute(
            "DELETE FROM docs WHERE (kind = ?1 AND key = ?2) OR path = ?3",
            params![row.kind, row.key, row.path],
        )?;
        self.connection().execute(
            &format!("INSERT INTO docs ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6)"),
            params![
                row.path,
                row.kind,
                row.key,
                row.base,
                row.hash,
                row.remote_updated_at
            ],
        )?;
        Ok(())
    }

    pub fn delete_document(&self, kind: &str, key: &str) -> Result<()> {
        self.connection().execute(
            "DELETE FROM docs WHERE kind = ?1 AND key = ?2",
            params![kind, key],
        )?;
        Ok(())
    }
}
