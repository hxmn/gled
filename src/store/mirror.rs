//! Writing synced GitLab data (migration 0003). Every function takes the raw API objects and
//! extracts the indexed columns; the object itself is stored in `raw`.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::{Result, Store};

pub(crate) fn now() -> String {
    jiff::Timestamp::now().to_string()
}

fn text_at(value: &Value, pointer: &str) -> Option<String> {
    value.pointer(pointer).and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    })
}
fn int_at(value: &Value, pointer: &str) -> Option<i64> {
    value.pointer(pointer).and_then(Value::as_i64)
}
fn float_at(value: &Value, pointer: &str) -> Option<f64> {
    value.pointer(pointer).and_then(Value::as_f64)
}
fn bool_at(value: &Value, pointer: &str) -> Option<bool> {
    value.pointer(pointer).and_then(Value::as_bool)
}
fn array_at<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Kind of item that owns discussions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noteable {
    MergeRequest,
    Issue,
}

impl Noteable {
    pub fn as_str(self) -> &'static str {
        match self {
            Noteable::MergeRequest => "MergeRequest",
            Noteable::Issue => "Issue",
        }
    }
}

/// Result of upserting an MR or issue.
#[derive(Debug, Clone, Copy)]
pub struct Upserted {
    pub id: i64,
    pub iid: i64,
    /// New, or `updated_at`/`user_notes_count` differ from the stored row.
    pub changed: bool,
    pub open: bool,
}

/// Collect user objects embedded anywhere in `value` (objects with `id`, `username`, and no
/// `path_with_namespace`), deduplicated by id.
pub fn collect_users(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Object(map) => {
            if map.get("username").is_some_and(Value::is_string)
                && map.get("id").is_some_and(Value::is_i64)
                && !map.contains_key("path_with_namespace")
                && !map.contains_key("iid")
            {
                let id = map["id"].as_i64();
                if !out.iter().any(|u| u["id"].as_i64() == id) {
                    let mut u = serde_json::Map::new();
                    for k in ["id", "username", "name", "state", "web_url", "locked"] {
                        if let Some(x) = map.get(k) {
                            u.insert(k.to_string(), x.clone());
                        }
                    }
                    out.push(Value::Object(u));
                }
            }
            for (_, child) in map {
                collect_users(child, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_users(x, out)),
        _ => {}
    }
}

pub fn upsert_users(connection: &Connection, users: &[Value]) -> Result<()> {
    let ts = now();
    let mut stmt = connection.prepare_cached(
        "INSERT INTO users (id, username, name, state, web_url, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET username = excluded.username, name = excluded.name,
             state = excluded.state, web_url = excluded.web_url, raw = excluded.raw,
             synced_at = excluded.synced_at",
    )?;
    for u in users {
        let (Some(id), Some(username)) = (int_at(u, "/id"), text_at(u, "/username")) else {
            continue;
        };
        stmt.execute(params![
            id,
            username,
            text_at(u, "/name"),
            text_at(u, "/state"),
            text_at(u, "/web_url"),
            u.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_members(connection: &Connection, members: &[Value]) -> Result<()> {
    let ts = now();
    upsert_users(connection, members)?;
    connection.execute("DELETE FROM members", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO members (user_id, access_level, expires_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for m in members {
        stmt.execute(params![
            int_at(m, "/id"),
            int_at(m, "/access_level").unwrap_or(0),
            text_at(m, "/expires_at"),
            m.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_labels(connection: &Connection, labels: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM labels", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO labels (id, name, color, description, priority, is_project_label, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for l in labels {
        stmt.execute(params![
            int_at(l, "/id"),
            text_at(l, "/name").unwrap_or_default(),
            text_at(l, "/color"),
            text_at(l, "/description"),
            int_at(l, "/priority"),
            bool_at(l, "/is_project_label").unwrap_or(true),
            l.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_milestones(connection: &Connection, milestones: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM milestones", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO milestones (id, iid, project_id, group_id, title, description, state,
             start_date, due_date, created_at, updated_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    for m in milestones {
        stmt.execute(params![
            int_at(m, "/id"),
            int_at(m, "/iid"),
            int_at(m, "/project_id"),
            int_at(m, "/group_id"),
            text_at(m, "/title").unwrap_or_default(),
            text_at(m, "/description"),
            text_at(m, "/state"),
            text_at(m, "/start_date"),
            text_at(m, "/due_date"),
            text_at(m, "/created_at"),
            text_at(m, "/updated_at"),
            m.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_branches(connection: &Connection, branches: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM branches", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO branches (name, commit_sha, commit_date, merged, protected, is_default, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for x in branches {
        stmt.execute(params![
            text_at(x, "/name").unwrap_or_default(),
            text_at(x, "/commit/id"),
            text_at(x, "/commit/committed_date"),
            bool_at(x, "/merged"),
            bool_at(x, "/protected"),
            bool_at(x, "/default"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_tags(connection: &Connection, tags: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM tags", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO tags (name, commit_sha, message, protected, created_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for x in tags {
        stmt.execute(params![
            text_at(x, "/name").unwrap_or_default(),
            text_at(x, "/commit/id"),
            text_at(x, "/message"),
            bool_at(x, "/protected"),
            text_at(x, "/created_at").or_else(|| text_at(x, "/commit/created_at")),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_protected(connection: &Connection, kind: &str, refs: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM protected_refs WHERE kind = ?1", [kind])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO protected_refs (kind, name, raw, synced_at) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for x in refs {
        stmt.execute(params![
            kind,
            text_at(x, "/name").unwrap_or_default(),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_releases(connection: &Connection, releases: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM releases", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO releases (tag_name, name, description, author_id, created_at, released_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for x in releases {
        stmt.execute(params![
            text_at(x, "/tag_name").unwrap_or_default(),
            text_at(x, "/name"),
            text_at(x, "/description"),
            int_at(x, "/author/id"),
            text_at(x, "/created_at"),
            text_at(x, "/released_at"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_wiki(connection: &Connection, pages: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM wiki_pages", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO wiki_pages (slug, title, format, content, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for x in pages {
        stmt.execute(params![
            text_at(x, "/slug").unwrap_or_default(),
            text_at(x, "/title").unwrap_or_default(),
            text_at(x, "/format").unwrap_or_else(|| "markdown".into()),
            text_at(x, "/content").unwrap_or_default(),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

/// Insert or replace one wiki page (after a push).
pub fn upsert_wiki_page(connection: &Connection, x: &Value) -> Result<()> {
    connection.execute(
        "INSERT OR REPLACE INTO wiki_pages (slug, title, format, content, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            text_at(x, "/slug").unwrap_or_default(),
            text_at(x, "/title").unwrap_or_default(),
            text_at(x, "/format").unwrap_or_else(|| "markdown".into()),
            text_at(x, "/content").unwrap_or_default(),
            x.to_string(),
            now()
        ],
    )?;
    Ok(())
}

pub fn delete_wiki_page(connection: &Connection, slug: &str) -> Result<()> {
    connection.execute("DELETE FROM wiki_pages WHERE slug = ?1", [slug])?;
    Ok(())
}

pub fn replace_environments(connection: &Connection, envs: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM environments", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO environments (id, name, state, tier, external_url, created_at, updated_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for x in envs {
        stmt.execute(params![
            int_at(x, "/id"),
            text_at(x, "/name").unwrap_or_default(),
            text_at(x, "/state"),
            text_at(x, "/tier"),
            text_at(x, "/external_url"),
            text_at(x, "/created_at"),
            text_at(x, "/updated_at"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_schedules(connection: &Connection, schedules: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM pipeline_schedules", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO pipeline_schedules (id, description, ref, cron, cron_timezone, active, next_run_at, owner_id, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?;
    for x in schedules {
        stmt.execute(params![
            int_at(x, "/id"),
            text_at(x, "/description"),
            text_at(x, "/ref"),
            text_at(x, "/cron"),
            text_at(x, "/cron_timezone"),
            bool_at(x, "/active"),
            text_at(x, "/next_run_at"),
            int_at(x, "/owner/id"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

/// Replace CI/CD variables. `keep_values=false` drops every value before storing (ADR-0006).
pub fn replace_variables(
    connection: &Connection,
    variables: &[Value],
    keep_values: bool,
) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM ci_variables", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO ci_variables (key, environment_scope, variable_type, protected, masked,
             hidden, raw_flag, description, value, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    for x in variables {
        let mut stripped = x.clone();
        if let Some(o) = stripped.as_object_mut() {
            o.remove("value");
        }
        stmt.execute(params![
            text_at(x, "/key").unwrap_or_default(),
            text_at(x, "/environment_scope").unwrap_or_else(|| "*".into()),
            text_at(x, "/variable_type"),
            bool_at(x, "/protected"),
            bool_at(x, "/masked"),
            bool_at(x, "/hidden"),
            bool_at(x, "/raw"),
            text_at(x, "/description"),
            if keep_values {
                text_at(x, "/value")
            } else {
                None
            },
            stripped.to_string(),
            ts
        ])?;
    }
    Ok(())
}

/// Replace packages; each package object may carry its files under `"_files"`.
pub fn replace_packages(connection: &Connection, packages: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM package_files", [])?;
    connection.execute("DELETE FROM packages", [])?;
    let mut pkg = connection.prepare_cached(
        "INSERT OR REPLACE INTO packages (id, name, version, package_type, status, created_at, size, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut file = connection.prepare_cached(
        "INSERT OR REPLACE INTO package_files (id, package_id, file_name, size, file_sha256, created_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for p in packages {
        let files = array_at(p, "/_files");
        let size: i64 = files.iter().filter_map(|f| int_at(f, "/size")).sum();
        let mut raw = p.clone();
        if let Some(o) = raw.as_object_mut() {
            o.remove("_files");
        }
        pkg.execute(params![
            int_at(p, "/id"),
            text_at(p, "/name").unwrap_or_default(),
            text_at(p, "/version"),
            text_at(p, "/package_type"),
            text_at(p, "/status"),
            text_at(p, "/created_at"),
            size,
            raw.to_string(),
            ts
        ])?;
        for x in files {
            file.execute(params![
                int_at(x, "/id"),
                int_at(p, "/id"),
                text_at(x, "/file_name").unwrap_or_default(),
                int_at(x, "/size"),
                text_at(x, "/file_sha256"),
                text_at(x, "/created_at"),
                x.to_string(),
                ts
            ])?;
        }
    }
    Ok(())
}

pub fn replace_epics(connection: &Connection, epics: &[Value]) -> Result<()> {
    let ts = now();
    connection.execute("DELETE FROM epics", [])?;
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO epics (id, iid, group_id, title, state, created_at, updated_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for x in epics {
        stmt.execute(params![
            int_at(x, "/id"),
            int_at(x, "/iid"),
            int_at(x, "/group_id"),
            text_at(x, "/title").unwrap_or_default(),
            text_at(x, "/state"),
            text_at(x, "/created_at"),
            text_at(x, "/updated_at"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

fn ids_of(value: &Value, pointer: &str) -> Vec<i64> {
    array_at(value, pointer)
        .iter()
        .filter_map(|u| int_at(u, "/id"))
        .collect()
}

fn label_names(value: &Value) -> Vec<String> {
    array_at(value, "/labels")
        .iter()
        .filter_map(|l| match l {
            Value::String(s) => Some(s.clone()),
            Value::Object(_) => text_at(l, "/name"),
            _ => None,
        })
        .collect()
}

fn previous(
    connection: &Connection,
    table: &str,
    id: i64,
) -> Result<Option<(Option<String>, Option<i64>)>> {
    Ok(connection
        .query_row(
            &format!("SELECT updated_at, user_notes_count FROM {table} WHERE id = ?1 AND deleted_at IS NULL"),
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

pub fn upsert_mr(connection: &Connection, x: &Value) -> Result<Upserted> {
    let id = int_at(x, "/id").unwrap_or_default();
    let prev = previous(connection, "merge_requests", id)?;
    let changed = prev != Some((text_at(x, "/updated_at"), int_at(x, "/user_notes_count")));
    connection.prepare_cached(
        "INSERT INTO merge_requests (id, iid, title, state, draft, author_id, source_branch, target_branch,
             milestone_id, sha, merge_commit_sha, squash_commit_sha, detailed_merge_status, user_notes_count,
             created_at, updated_at, merged_at, closed_at, merge_user_id, web_url, raw, synced_at, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, NULL)
         ON CONFLICT (id) DO UPDATE SET iid = excluded.iid, title = excluded.title, state = excluded.state,
             draft = excluded.draft, author_id = excluded.author_id, source_branch = excluded.source_branch,
             target_branch = excluded.target_branch, milestone_id = excluded.milestone_id, sha = excluded.sha,
             merge_commit_sha = excluded.merge_commit_sha, squash_commit_sha = excluded.squash_commit_sha,
             detailed_merge_status = excluded.detailed_merge_status,
             user_notes_count = excluded.user_notes_count, created_at = excluded.created_at,
             updated_at = excluded.updated_at, merged_at = excluded.merged_at, closed_at = excluded.closed_at,
             merge_user_id = excluded.merge_user_id, web_url = excluded.web_url, raw = excluded.raw,
             synced_at = excluded.synced_at, deleted_at = NULL",
    )?
    .execute(params![
        id,
        int_at(x, "/iid"),
        text_at(x, "/title").unwrap_or_default(),
        text_at(x, "/state").unwrap_or_default(),
        bool_at(x, "/draft").unwrap_or(false),
        int_at(x, "/author/id"),
        text_at(x, "/source_branch"),
        text_at(x, "/target_branch"),
        int_at(x, "/milestone/id"),
        text_at(x, "/sha"),
        text_at(x, "/merge_commit_sha"),
        text_at(x, "/squash_commit_sha"),
        text_at(x, "/detailed_merge_status"),
        int_at(x, "/user_notes_count"),
        text_at(x, "/created_at"),
        text_at(x, "/updated_at"),
        text_at(x, "/merged_at"),
        text_at(x, "/closed_at"),
        int_at(x, "/merge_user/id").or_else(|| int_at(x, "/merged_by/id")),
        text_at(x, "/web_url"),
        x.to_string(),
        now()
    ])?;
    connection.execute("DELETE FROM mr_labels WHERE mr_id = ?1", [id])?;
    connection.execute("DELETE FROM mr_assignees WHERE mr_id = ?1", [id])?;
    connection.execute("DELETE FROM mr_reviewers WHERE mr_id = ?1", [id])?;
    for l in label_names(x) {
        connection.execute(
            "INSERT OR IGNORE INTO mr_labels (mr_id, label) VALUES (?1, ?2)",
            params![id, l],
        )?;
    }
    for u in ids_of(x, "/assignees") {
        connection.execute(
            "INSERT OR IGNORE INTO mr_assignees (mr_id, user_id) VALUES (?1, ?2)",
            params![id, u],
        )?;
    }
    for u in ids_of(x, "/reviewers") {
        connection.execute(
            "INSERT OR IGNORE INTO mr_reviewers (mr_id, user_id) VALUES (?1, ?2)",
            params![id, u],
        )?;
    }
    Ok(Upserted {
        id,
        iid: int_at(x, "/iid").unwrap_or_default(),
        changed,
        open: text_at(x, "/state").as_deref() == Some("opened"),
    })
}

pub fn upsert_issue(connection: &Connection, x: &Value) -> Result<Upserted> {
    let id = int_at(x, "/id").unwrap_or_default();
    let prev = previous(connection, "issues", id)?;
    let changed = prev != Some((text_at(x, "/updated_at"), int_at(x, "/user_notes_count")));
    connection.prepare_cached(
        "INSERT INTO issues (id, iid, title, state, issue_type, confidential, author_id, milestone_id, due_date,
             weight, user_notes_count, created_at, updated_at, closed_at, closed_by_id, web_url, raw, synced_at, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, NULL)
         ON CONFLICT (id) DO UPDATE SET iid = excluded.iid, title = excluded.title, state = excluded.state,
             issue_type = excluded.issue_type, confidential = excluded.confidential,
             author_id = excluded.author_id, milestone_id = excluded.milestone_id, due_date = excluded.due_date,
             weight = excluded.weight, user_notes_count = excluded.user_notes_count,
             created_at = excluded.created_at, updated_at = excluded.updated_at, closed_at = excluded.closed_at,
             closed_by_id = excluded.closed_by_id, web_url = excluded.web_url, raw = excluded.raw,
             synced_at = excluded.synced_at, deleted_at = NULL",
    )?
    .execute(params![
        id,
        int_at(x, "/iid"),
        text_at(x, "/title").unwrap_or_default(),
        text_at(x, "/state").unwrap_or_default(),
        text_at(x, "/issue_type"),
        bool_at(x, "/confidential").unwrap_or(false),
        int_at(x, "/author/id"),
        int_at(x, "/milestone/id"),
        text_at(x, "/due_date"),
        int_at(x, "/weight"),
        int_at(x, "/user_notes_count"),
        text_at(x, "/created_at"),
        text_at(x, "/updated_at"),
        text_at(x, "/closed_at"),
        int_at(x, "/closed_by/id"),
        text_at(x, "/web_url"),
        x.to_string(),
        now()
    ])?;
    connection.execute("DELETE FROM issue_labels WHERE issue_id = ?1", [id])?;
    connection.execute("DELETE FROM issue_assignees WHERE issue_id = ?1", [id])?;
    for l in label_names(x) {
        connection.execute(
            "INSERT OR IGNORE INTO issue_labels (issue_id, label) VALUES (?1, ?2)",
            params![id, l],
        )?;
    }
    for u in ids_of(x, "/assignees") {
        connection.execute(
            "INSERT OR IGNORE INTO issue_assignees (issue_id, user_id) VALUES (?1, ?2)",
            params![id, u],
        )?;
    }
    Ok(Upserted {
        id,
        iid: int_at(x, "/iid").unwrap_or_default(),
        changed,
        open: text_at(x, "/state").as_deref() == Some("opened"),
    })
}

/// Replace all discussions (and their notes) of one MR or issue.
pub fn replace_discussions(
    connection: &Connection,
    kind: Noteable,
    iid: i64,
    discussions: &[Value],
) -> Result<()> {
    let ts = now();
    connection.execute(
        "DELETE FROM discussions WHERE noteable_type = ?1 AND noteable_iid = ?2",
        params![kind.as_str(), iid],
    )?;
    let mut disc = connection.prepare_cached(
        "INSERT OR REPLACE INTO discussions (id, noteable_type, noteable_iid, individual_note, position, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut note = connection.prepare_cached(
        "INSERT OR REPLACE INTO notes (id, discussion_id, noteable_type, noteable_iid, position, author_id, body,
             system, internal, type, resolvable, resolved, resolved_by_id, created_at, updated_at, diff_position,
             raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    )?;
    for (pos, d) in discussions.iter().enumerate() {
        let did = text_at(d, "/id").unwrap_or_default();
        disc.execute(params![
            did,
            kind.as_str(),
            iid,
            bool_at(d, "/individual_note").unwrap_or(false),
            pos as i64,
            d.to_string(),
            ts
        ])?;
        for (npos, n) in array_at(d, "/notes").iter().enumerate() {
            note.execute(params![
                int_at(n, "/id"),
                did,
                kind.as_str(),
                iid,
                npos as i64,
                int_at(n, "/author/id"),
                text_at(n, "/body").unwrap_or_default(),
                bool_at(n, "/system").unwrap_or(false),
                bool_at(n, "/internal")
                    .or_else(|| bool_at(n, "/confidential"))
                    .unwrap_or(false),
                text_at(n, "/type"),
                bool_at(n, "/resolvable").unwrap_or(false),
                bool_at(n, "/resolved"),
                int_at(n, "/resolved_by/id"),
                text_at(n, "/created_at"),
                text_at(n, "/updated_at"),
                n.get("position")
                    .filter(|p| !p.is_null())
                    .map(Value::to_string),
                n.to_string(),
                ts
            ])?;
        }
    }
    let table = match kind {
        Noteable::MergeRequest => "merge_requests",
        Noteable::Issue => "issues",
    };
    connection.execute(
        &format!("UPDATE {table} SET discussions_synced_at = ?1 WHERE iid = ?2"),
        params![ts, iid],
    )?;
    Ok(())
}

pub fn upsert_approvals(connection: &Connection, mr_id: i64, x: &Value) -> Result<()> {
    let approved_by: Vec<String> = array_at(x, "/approved_by")
        .iter()
        .filter_map(|a| text_at(a, "/user/username"))
        .collect();
    connection.execute(
        "INSERT OR REPLACE INTO mr_approvals (mr_id, approved, approved_by, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            mr_id,
            bool_at(x, "/approved"),
            serde_json::to_string(&approved_by).unwrap_or_default(),
            x.to_string(),
            now()
        ],
    )?;
    Ok(())
}

pub fn upsert_pipeline(connection: &Connection, x: &Value, is_child: bool) -> Result<()> {
    connection.prepare_cached(
        "INSERT INTO pipelines (id, iid, sha, ref, status, source, name, user_id, created_at, updated_at,
             started_at, finished_at, duration, queued_duration, is_child, web_url, raw, synced_at, deleted_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, NULL)
         ON CONFLICT (id) DO UPDATE SET iid = excluded.iid, sha = excluded.sha, ref = excluded.ref,
             status = excluded.status, source = excluded.source, name = excluded.name, user_id = excluded.user_id,
             created_at = excluded.created_at, updated_at = excluded.updated_at, started_at = excluded.started_at,
             finished_at = excluded.finished_at, duration = excluded.duration,
             queued_duration = excluded.queued_duration, is_child = MAX(is_child, excluded.is_child),
             web_url = excluded.web_url, raw = excluded.raw, synced_at = excluded.synced_at, deleted_at = NULL",
    )?
    .execute(params![
        int_at(x, "/id"),
        int_at(x, "/iid"),
        text_at(x, "/sha"),
        text_at(x, "/ref"),
        text_at(x, "/status"),
        text_at(x, "/source"),
        text_at(x, "/name"),
        int_at(x, "/user/id"),
        text_at(x, "/created_at"),
        text_at(x, "/updated_at"),
        text_at(x, "/started_at"),
        text_at(x, "/finished_at"),
        int_at(x, "/duration"),
        float_at(x, "/queued_duration"),
        is_child,
        text_at(x, "/web_url"),
        x.to_string(),
        now()
    ])?;
    Ok(())
}

/// Replace the jobs of one kind (`build` or `bridge`) of a pipeline, with artifact metadata.
pub fn replace_jobs(
    connection: &Connection,
    pipeline_id: i64,
    kind: &str,
    jobs: &[Value],
) -> Result<()> {
    let ts = now();
    connection.execute(
        "DELETE FROM jobs WHERE pipeline_id = ?1 AND kind = ?2",
        params![pipeline_id, kind],
    )?;
    let mut job = connection.prepare_cached(
        "INSERT OR REPLACE INTO jobs (id, pipeline_id, kind, name, stage, status, ref, tag, allow_failure, retried,
             failure_reason, created_at, started_at, finished_at, erased_at, duration, queued_duration, runner_id,
             user_id, artifacts_size, artifacts_expire_at, downstream_pipeline_id, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
    )?;
    let mut art = connection.prepare_cached(
        "INSERT OR REPLACE INTO job_artifacts (job_id, file_type, filename, file_format, size)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for x in jobs {
        let artifacts = array_at(x, "/artifacts");
        let size: i64 = artifacts.iter().filter_map(|a| int_at(a, "/size")).sum();
        job.execute(params![
            int_at(x, "/id"),
            pipeline_id,
            kind,
            text_at(x, "/name").unwrap_or_default(),
            text_at(x, "/stage"),
            text_at(x, "/status"),
            text_at(x, "/ref"),
            bool_at(x, "/tag"),
            bool_at(x, "/allow_failure"),
            bool_at(x, "/retried"),
            text_at(x, "/failure_reason"),
            text_at(x, "/created_at"),
            text_at(x, "/started_at"),
            text_at(x, "/finished_at"),
            text_at(x, "/erased_at"),
            float_at(x, "/duration"),
            float_at(x, "/queued_duration"),
            int_at(x, "/runner/id"),
            int_at(x, "/user/id"),
            size,
            text_at(x, "/artifacts_expire_at"),
            int_at(x, "/downstream_pipeline/id"),
            x.to_string(),
            ts
        ])?;
        let job_id = int_at(x, "/id");
        for a in artifacts {
            art.execute(params![
                job_id,
                text_at(a, "/file_type").unwrap_or_default(),
                text_at(a, "/filename").unwrap_or_default(),
                text_at(a, "/file_format"),
                int_at(a, "/size")
            ])?;
        }
    }
    Ok(())
}

pub fn upsert_deployment(connection: &Connection, x: &Value) -> Result<()> {
    connection.prepare_cached(
        "INSERT OR REPLACE INTO deployments (id, iid, ref, sha, status, environment_name, deployable_id, user_id,
             created_at, updated_at, finished_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?
    .execute(params![
        int_at(x, "/id"),
        int_at(x, "/iid"),
        text_at(x, "/ref"),
        text_at(x, "/sha"),
        text_at(x, "/status"),
        text_at(x, "/environment/name"),
        int_at(x, "/deployable/id"),
        int_at(x, "/user/id"),
        text_at(x, "/created_at"),
        text_at(x, "/updated_at"),
        text_at(x, "/finished_at").or_else(|| text_at(x, "/deployable/finished_at")),
        x.to_string(),
        now()
    ])?;
    Ok(())
}

/// Replace the resource events of one kind (`label`, `state`, `milestone`) of an MR/issue.
pub fn upsert_resource_events(
    connection: &Connection,
    kind: &str,
    noteable: Noteable,
    iid: i64,
    events: &[Value],
) -> Result<()> {
    let mut stmt = connection.prepare_cached(
        "INSERT OR REPLACE INTO resource_events (kind, id, noteable_type, noteable_iid, user_id, created_at, raw)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for e in events {
        stmt.execute(params![
            kind,
            int_at(e, "/id"),
            noteable.as_str(),
            iid,
            int_at(e, "/user/id"),
            text_at(e, "/created_at"),
            e.to_string()
        ])?;
    }
    Ok(())
}

/// Mark rows of `table` whose `iid` is not in `present` as deleted; returns how many.
pub fn mark_missing_deleted(
    connection: &Connection,
    table: &str,
    present: &[i64],
) -> Result<usize> {
    connection.execute_batch("CREATE TEMP TABLE IF NOT EXISTS present_iids (iid INTEGER PRIMARY KEY); DELETE FROM present_iids;")?;
    {
        let mut ins =
            connection.prepare_cached("INSERT OR IGNORE INTO present_iids (iid) VALUES (?1)")?;
        for iid in present {
            ins.execute([iid])?;
        }
    }
    let n = connection.execute(
        &format!(
            "UPDATE {table} SET deleted_at = ?1 WHERE deleted_at IS NULL AND iid NOT IN (SELECT iid FROM present_iids)"
        ),
        [now()],
    )?;
    Ok(n)
}

impl Store {
    pub fn watermark(&self, resource: &str) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT watermark FROM sync_state WHERE resource = ?1",
                [resource],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn last_reconcile(&self, resource: &str) -> Result<Option<String>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT last_reconcile_at FROM sync_state WHERE resource = ?1",
                [resource],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    /// Record a completed sync of `resource`. `watermark: None` keeps the stored one.
    pub fn set_synced(
        &self,
        resource: &str,
        watermark: Option<&str>,
        reconciled: bool,
    ) -> Result<()> {
        let ts = now();
        self.connection().execute(
            "INSERT INTO sync_state (resource, watermark, last_sync_at, last_reconcile_at)
             VALUES (?1, ?2, ?3, CASE WHEN ?4 THEN ?3 END)
             ON CONFLICT (resource) DO UPDATE SET
                 watermark = COALESCE(excluded.watermark, sync_state.watermark),
                 last_sync_at = excluded.last_sync_at,
                 last_reconcile_at = CASE WHEN ?4 THEN excluded.last_sync_at ELSE sync_state.last_reconcile_at END",
            params![resource, watermark, ts, reconciled],
        )?;
        Ok(())
    }

    pub fn set_feature(&self, feature: &str, available: bool) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO instance_features (feature, available, checked_at) VALUES (?1, ?2, ?3)",
            params![feature, available, now()],
        )?;
        Ok(())
    }

    /// iids of open MRs (or issues) in the DB.
    pub fn open_iids(&self, kind: Noteable) -> Result<Vec<i64>> {
        let table = match kind {
            Noteable::MergeRequest => "merge_requests",
            Noteable::Issue => "issues",
        };
        let mut stmt = self.connection().prepare(&format!(
            "SELECT iid FROM {table} WHERE state = 'opened' AND deleted_at IS NULL ORDER BY iid"
        ))?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `(id, iid)` of every MR/issue not marked deleted.
    pub fn all_iids(&self, kind: Noteable) -> Result<Vec<(i64, i64)>> {
        let table = match kind {
            Noteable::MergeRequest => "merge_requests",
            Noteable::Issue => "issues",
        };
        let mut stmt = self.connection().prepare(&format!(
            "SELECT id, iid FROM {table} WHERE deleted_at IS NULL ORDER BY iid"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn record_blob(&self, kind: &str, ref_id: i64, path: &str, size: i64) -> Result<()> {
        self.connection().execute(
            "INSERT OR REPLACE INTO blobs (kind, ref_id, path, size, downloaded_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, ref_id, path, size, now()],
        )?;
        Ok(())
    }

    pub fn blob_size(&self, kind: &str, ref_id: i64) -> Result<Option<i64>> {
        Ok(self
            .connection()
            .query_row(
                "SELECT size FROM blobs WHERE kind = ?1 AND ref_id = ?2",
                params![kind, ref_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Row count of a table (tests, summaries).
    pub fn count(&self, table: &str) -> Result<i64> {
        Ok(self
            .connection()
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn collects_embedded_users_once() {
        let mr = json!({
            "id": 1, "iid": 1,
            "author": {"id": 1, "username": "root", "name": "Admin", "avatar_url": "x"},
            "assignees": [{"id": 1, "username": "root"}, {"id": 2, "username": "bob"}],
            "milestone": {"id": 9, "iid": 1, "title": "v1"},
            "project": {"id": 5, "path_with_namespace": "a/b", "username": "nope"}
        });
        let mut users = Vec::new();
        collect_users(&mr, &mut users);
        let names: Vec<_> = users
            .iter()
            .map(|u| u["username"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["root", "bob"]);
        assert!(users[0].get("avatar_url").is_none());
    }

    #[test]
    fn mr_upsert_detects_changes_and_children() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        let mr = json!({"id": 10, "iid": 1, "title": "T", "state": "opened", "updated_at": "2026-01-01T00:00:00Z",
            "user_notes_count": 1, "labels": ["a", "b"], "assignees": [{"id": 1, "username": "u"}], "reviewers": []});
        let u = upsert_mr(st.connection(), &mr).unwrap();
        assert!(u.changed && u.open);
        assert!(!upsert_mr(st.connection(), &mr).unwrap().changed);
        let mut mr2 = mr.clone();
        mr2["user_notes_count"] = json!(2);
        assert!(upsert_mr(st.connection(), &mr2).unwrap().changed);
        assert_eq!(st.count("mr_labels").unwrap(), 2);
        assert_eq!(st.count("mr_assignees").unwrap(), 1);
        assert_eq!(
            mark_missing_deleted(st.connection(), "merge_requests", &[]).unwrap(),
            1
        );
        assert!(upsert_mr(st.connection(), &mr2).unwrap().changed);
    }

    #[test]
    fn variables_drop_values_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        let vars =
            [json!({"key": "K", "value": "secret", "environment_scope": "*", "masked": true})];
        replace_variables(st.connection(), &vars, false).unwrap();
        let (value, raw): (Option<String>, String) = st
            .connection()
            .query_row("SELECT value, raw FROM ci_variables", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(value, None);
        assert!(!raw.contains("secret"));
        replace_variables(st.connection(), &vars, true).unwrap();
        let value: Option<String> = st
            .connection()
            .query_row("SELECT value FROM ci_variables", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value.as_deref(), Some("secret"));
    }

    #[test]
    fn watermark_survives_a_sync_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        assert_eq!(st.watermark("mrs").unwrap(), None);
        st.set_synced("mrs", Some("2026-01-01T00:00:00Z"), true)
            .unwrap();
        st.set_synced("mrs", None, false).unwrap();
        assert_eq!(
            st.watermark("mrs").unwrap().as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert!(st.last_reconcile("mrs").unwrap().is_some());
    }
}
