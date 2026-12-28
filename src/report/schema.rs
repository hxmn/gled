//! Documentation of the analysis views (`docs/schema.md`, generated and checked by a test).

use crate::store::{Result, Store};

/// Every public view with a one-line description.
pub const VIEWS: &[(&str, &str)] = &[
    (
        "v_merge_requests",
        "Merge requests with author, milestone, labels, assignees, reviewers and hours to merge.",
    ),
    (
        "v_mr_flow",
        "Review flow per MR: first review (first non-system comment by someone other than the author), hours to first review and to merge.",
    ),
    (
        "v_issues",
        "Issues with author, milestone, labels, assignees and age in days (until closed, or until now).",
    ),
    (
        "v_notes",
        "All comments and system notes of MRs and issues, with author.",
    ),
    (
        "v_pipelines",
        "Pipelines (within `fetch.pipelines.since`) with job counts and failed (non-allowed) job counts.",
    ),
    (
        "v_jobs",
        "Jobs (including retried ones and trigger jobs) with their pipeline's commit SHA.",
    ),
    (
        "v_artifacts",
        "Artifact files of jobs (job logs excluded) with size and age.",
    ),
    (
        "v_packages",
        "Package versions with total size, file count and age.",
    ),
];

/// `(column, declared type)` of a view.
pub fn columns(store: &Store, view: &str) -> Result<Vec<(String, String)>> {
    let mut stmt = store
        .connection()
        .prepare(&format!("PRAGMA table_info({view})"))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The content of `docs/schema.md`.
pub fn markdown(store: &Store) -> Result<String> {
    let mut s = String::from(
        "# SQL views\n\n\
         <!-- Generated from src/report/schema.rs and migrations; run `GLED_UPDATE_DOCS=1 cargo test schema_docs` to update. -->\n\n\
         `gled sql` runs read-only queries against the workspace database (`.gled/gled.db`). The views below are\n\
         the stable contract: columns are only ever added. Base tables (`merge_requests`, `notes`, `jobs`, …) are\n\
         internal and may change between versions; every base table also keeps the full GitLab object in a `raw`\n\
         JSON column (use `json_extract(raw, '$.field')`).\n\n\
         Timestamps are RFC 3339 text in UTC; use SQLite's `julianday()` / `strftime()` for arithmetic.\n\n\
         ```sh\n\
         gled sql \"SELECT author, count(*) FROM v_merge_requests WHERE state = 'merged' GROUP BY author\"\n\
         gled sql --format csv \"SELECT * FROM v_jobs WHERE status = 'failed'\" > failed.csv\n\
         gled sql --schema\n\
         ```\n",
    );
    for (view, doc) in VIEWS {
        s.push_str(&format!(
            "\n## `{view}`\n\n{doc}\n\n| Column | Type |\n|--------|------|\n"
        ));
        for (c, t) in columns(store, view)? {
            s.push_str(&format!(
                "| `{c}` | {} |\n",
                if t.is_empty() { "any" } else { &t }
            ));
        }
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_exist_and_select() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        for (v, _) in VIEWS {
            st.connection()
                .prepare(&format!("SELECT * FROM {v}"))
                .unwrap_or_else(|e| panic!("{v}: {e}"));
            assert!(!columns(&st, v).unwrap().is_empty(), "{v}");
        }
    }

    #[test]
    fn schema_docs_up_to_date() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        let expected = markdown(&st).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/schema.md");
        if std::env::var_os("GLED_UPDATE_DOCS").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap_or_default(),
            expected,
            "docs/schema.md is stale; run `GLED_UPDATE_DOCS=1 cargo test schema_docs`"
        );
    }
}
