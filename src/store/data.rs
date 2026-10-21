//! Writing synced GitLab data (migration 0003). Every function takes the raw API objects and
//! extracts the indexed columns; the object itself is stored in `raw`.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use super::{Result, Store};

pub(crate) fn now() -> String {
    jiff::Timestamp::now().to_string()
}

fn s(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr).and_then(|x| match x {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    })
}
fn i(v: &Value, ptr: &str) -> Option<i64> {
    v.pointer(ptr).and_then(Value::as_i64)
}
fn f(v: &Value, ptr: &str) -> Option<f64> {
    v.pointer(ptr).and_then(Value::as_f64)
}
fn b(v: &Value, ptr: &str) -> Option<bool> {
    v.pointer(ptr).and_then(Value::as_bool)
}
fn arr<'a>(v: &'a Value, ptr: &str) -> &'a [Value] {
    v.pointer(ptr)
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

/// Collect user objects embedded anywhere in `v` (objects with `id`, `username`, and no
/// `path_with_namespace`), deduplicated by id.
pub fn collect_users(v: &Value, out: &mut Vec<Value>) {
    match v {
        Value::Object(map) => {
            if map.get("username").is_some_and(Value::is_string)
                && map.get("id").is_some_and(Value::is_i64)
                && !map.contains_key("path_with_namespace")
                && !map.contains_key("iid")
            {
                let id = map["id"].as_i64();
                if !out.iter().any(|u| u["id"].as_i64() == id) {
                    // Keep only user fields, not nested data.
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

pub fn upsert_users(conn: &Connection, users: &[Value]) -> Result<()> {
    let ts = now();
    let mut stmt = conn.prepare_cached(
        "INSERT INTO users (id, username, name, state, web_url, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (id) DO UPDATE SET username = excluded.username, name = excluded.name,
             state = excluded.state, web_url = excluded.web_url, raw = excluded.raw,
             synced_at = excluded.synced_at",
    )?;
    for u in users {
        let (Some(id), Some(username)) = (i(u, "/id"), s(u, "/username")) else {
            continue;
        };
        stmt.execute(params![
            id,
            username,
            s(u, "/name"),
            s(u, "/state"),
            s(u, "/web_url"),
            u.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_members(conn: &Connection, members: &[Value]) -> Result<()> {
    let ts = now();
    upsert_users(conn, members)?;
    conn.execute("DELETE FROM members", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO members (user_id, access_level, expires_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for m in members {
        stmt.execute(params![
            i(m, "/id"),
            i(m, "/access_level").unwrap_or(0),
            s(m, "/expires_at"),
            m.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_labels(conn: &Connection, labels: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM labels", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO labels (id, name, color, description, priority, is_project_label, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for l in labels {
        stmt.execute(params![
            i(l, "/id"),
            s(l, "/name").unwrap_or_default(),
            s(l, "/color"),
            s(l, "/description"),
            i(l, "/priority"),
            b(l, "/is_project_label").unwrap_or(true),
            l.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_milestones(conn: &Connection, milestones: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM milestones", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO milestones (id, iid, project_id, group_id, title, description, state,
             start_date, due_date, created_at, updated_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    for m in milestones {
        stmt.execute(params![
            i(m, "/id"),
            i(m, "/iid"),
            i(m, "/project_id"),
            i(m, "/group_id"),
            s(m, "/title").unwrap_or_default(),
            s(m, "/description"),
            s(m, "/state"),
            s(m, "/start_date"),
            s(m, "/due_date"),
            s(m, "/created_at"),
            s(m, "/updated_at"),
            m.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_branches(conn: &Connection, branches: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM branches", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO branches (name, commit_sha, commit_date, merged, protected, is_default, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for x in branches {
        stmt.execute(params![
            s(x, "/name").unwrap_or_default(),
            s(x, "/commit/id"),
            s(x, "/commit/committed_date"),
            b(x, "/merged"),
            b(x, "/protected"),
            b(x, "/default"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_tags(conn: &Connection, tags: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM tags", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO tags (name, commit_sha, message, protected, created_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for x in tags {
        stmt.execute(params![
            s(x, "/name").unwrap_or_default(),
            s(x, "/commit/id"),
            s(x, "/message"),
            b(x, "/protected"),
            s(x, "/created_at").or_else(|| s(x, "/commit/created_at")),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_protected(conn: &Connection, kind: &str, refs: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM protected_refs WHERE kind = ?1", [kind])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO protected_refs (kind, name, raw, synced_at) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for x in refs {
        stmt.execute(params![
            kind,
            s(x, "/name").unwrap_or_default(),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_releases(conn: &Connection, releases: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM releases", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO releases (tag_name, name, description, author_id, created_at, released_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for x in releases {
        stmt.execute(params![
            s(x, "/tag_name").unwrap_or_default(),
            s(x, "/name"),
            s(x, "/description"),
            i(x, "/author/id"),
            s(x, "/created_at"),
            s(x, "/released_at"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_wiki(conn: &Connection, pages: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM wiki_pages", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO wiki_pages (slug, title, format, content, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for x in pages {
        stmt.execute(params![
            s(x, "/slug").unwrap_or_default(),
            s(x, "/title").unwrap_or_default(),
            s(x, "/format").unwrap_or_else(|| "markdown".into()),
            s(x, "/content").unwrap_or_default(),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

/// Insert or replace one wiki page (after a push).
pub fn upsert_wiki_page(conn: &Connection, x: &Value) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO wiki_pages (slug, title, format, content, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            s(x, "/slug").unwrap_or_default(),
            s(x, "/title").unwrap_or_default(),
            s(x, "/format").unwrap_or_else(|| "markdown".into()),
            s(x, "/content").unwrap_or_default(),
            x.to_string(),
            now()
        ],
    )?;
    Ok(())
}

pub fn delete_wiki_page(conn: &Connection, slug: &str) -> Result<()> {
    conn.execute("DELETE FROM wiki_pages WHERE slug = ?1", [slug])?;
    Ok(())
}

pub fn replace_environments(conn: &Connection, envs: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM environments", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO environments (id, name, state, tier, external_url, created_at, updated_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for x in envs {
        stmt.execute(params![
            i(x, "/id"),
            s(x, "/name").unwrap_or_default(),
            s(x, "/state"),
            s(x, "/tier"),
            s(x, "/external_url"),
            s(x, "/created_at"),
            s(x, "/updated_at"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

pub fn replace_schedules(conn: &Connection, schedules: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM pipeline_schedules", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO pipeline_schedules (id, description, ref, cron, cron_timezone, active, next_run_at, owner_id, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?;
    for x in schedules {
        stmt.execute(params![
            i(x, "/id"),
            s(x, "/description"),
            s(x, "/ref"),
            s(x, "/cron"),
            s(x, "/cron_timezone"),
            b(x, "/active"),
            s(x, "/next_run_at"),
            i(x, "/owner/id"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

/// Replace CI/CD variables. `keep_values=false` drops every value before storing (ADR-0006).
pub fn replace_variables(conn: &Connection, vars: &[Value], keep_values: bool) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM ci_variables", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO ci_variables (key, environment_scope, variable_type, protected, masked,
             hidden, raw_flag, description, value, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    for x in vars {
        let mut stripped = x.clone();
        if let Some(o) = stripped.as_object_mut() {
            o.remove("value");
        }
        stmt.execute(params![
            s(x, "/key").unwrap_or_default(),
            s(x, "/environment_scope").unwrap_or_else(|| "*".into()),
            s(x, "/variable_type"),
            b(x, "/protected"),
            b(x, "/masked"),
            b(x, "/hidden"),
            b(x, "/raw"),
            s(x, "/description"),
            if keep_values { s(x, "/value") } else { None },
            stripped.to_string(),
            ts
        ])?;
    }
    Ok(())
}

/// Replace packages; each package object may carry its files under `"_files"`.
pub fn replace_packages(conn: &Connection, packages: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM package_files", [])?;
    conn.execute("DELETE FROM packages", [])?;
    let mut pkg = conn.prepare_cached(
        "INSERT OR REPLACE INTO packages (id, name, version, package_type, status, created_at, size, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut file = conn.prepare_cached(
        "INSERT OR REPLACE INTO package_files (id, package_id, file_name, size, file_sha256, created_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for p in packages {
        let files = arr(p, "/_files");
        let size: i64 = files.iter().filter_map(|f| i(f, "/size")).sum();
        let mut raw = p.clone();
        if let Some(o) = raw.as_object_mut() {
            o.remove("_files");
        }
        pkg.execute(params![
            i(p, "/id"),
            s(p, "/name").unwrap_or_default(),
            s(p, "/version"),
            s(p, "/package_type"),
            s(p, "/status"),
            s(p, "/created_at"),
            size,
            raw.to_string(),
            ts
        ])?;
        for x in files {
            file.execute(params![
                i(x, "/id"),
                i(p, "/id"),
                s(x, "/file_name").unwrap_or_default(),
                i(x, "/size"),
                s(x, "/file_sha256"),
                s(x, "/created_at"),
                x.to_string(),
                ts
            ])?;
        }
    }
    Ok(())
}

pub fn replace_epics(conn: &Connection, epics: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute("DELETE FROM epics", [])?;
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO epics (id, iid, group_id, title, state, created_at, updated_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for x in epics {
        stmt.execute(params![
            i(x, "/id"),
            i(x, "/iid"),
            i(x, "/group_id"),
            s(x, "/title").unwrap_or_default(),
            s(x, "/state"),
            s(x, "/created_at"),
            s(x, "/updated_at"),
            x.to_string(),
            ts
        ])?;
    }
    Ok(())
}

fn ids_of(v: &Value, ptr: &str) -> Vec<i64> {
    arr(v, ptr).iter().filter_map(|u| i(u, "/id")).collect()
}

fn label_names(v: &Value) -> Vec<String> {
    arr(v, "/labels")
        .iter()
        .filter_map(|l| match l {
            Value::String(s) => Some(s.clone()),
            Value::Object(_) => s(l, "/name"),
            _ => None,
        })
        .collect()
}

fn previous(
    conn: &Connection,
    table: &str,
    id: i64,
) -> Result<Option<(Option<String>, Option<i64>)>> {
    Ok(conn
        .query_row(
            &format!("SELECT updated_at, user_notes_count FROM {table} WHERE id = ?1 AND deleted_at IS NULL"),
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

pub fn upsert_mr(conn: &Connection, x: &Value) -> Result<Upserted> {
    let id = i(x, "/id").unwrap_or_default();
    let prev = previous(conn, "merge_requests", id)?;
    let changed = prev != Some((s(x, "/updated_at"), i(x, "/user_notes_count")));
    conn.prepare_cached(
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
        i(x, "/iid"),
        s(x, "/title").unwrap_or_default(),
        s(x, "/state").unwrap_or_default(),
        b(x, "/draft").unwrap_or(false),
        i(x, "/author/id"),
        s(x, "/source_branch"),
        s(x, "/target_branch"),
        i(x, "/milestone/id"),
        s(x, "/sha"),
        s(x, "/merge_commit_sha"),
        s(x, "/squash_commit_sha"),
        s(x, "/detailed_merge_status"),
        i(x, "/user_notes_count"),
        s(x, "/created_at"),
        s(x, "/updated_at"),
        s(x, "/merged_at"),
        s(x, "/closed_at"),
        i(x, "/merge_user/id").or_else(|| i(x, "/merged_by/id")),
        s(x, "/web_url"),
        x.to_string(),
        now()
    ])?;
    conn.execute("DELETE FROM mr_labels WHERE mr_id = ?1", [id])?;
    conn.execute("DELETE FROM mr_assignees WHERE mr_id = ?1", [id])?;
    conn.execute("DELETE FROM mr_reviewers WHERE mr_id = ?1", [id])?;
    for l in label_names(x) {
        conn.execute(
            "INSERT OR IGNORE INTO mr_labels (mr_id, label) VALUES (?1, ?2)",
            params![id, l],
        )?;
    }
    for u in ids_of(x, "/assignees") {
        conn.execute(
            "INSERT OR IGNORE INTO mr_assignees (mr_id, user_id) VALUES (?1, ?2)",
            params![id, u],
        )?;
    }
    for u in ids_of(x, "/reviewers") {
        conn.execute(
            "INSERT OR IGNORE INTO mr_reviewers (mr_id, user_id) VALUES (?1, ?2)",
            params![id, u],
        )?;
    }
    Ok(Upserted {
        id,
        iid: i(x, "/iid").unwrap_or_default(),
        changed,
        open: s(x, "/state").as_deref() == Some("opened"),
    })
}

pub fn upsert_issue(conn: &Connection, x: &Value) -> Result<Upserted> {
    let id = i(x, "/id").unwrap_or_default();
    let prev = previous(conn, "issues", id)?;
    let changed = prev != Some((s(x, "/updated_at"), i(x, "/user_notes_count")));
    conn.prepare_cached(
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
        i(x, "/iid"),
        s(x, "/title").unwrap_or_default(),
        s(x, "/state").unwrap_or_default(),
        s(x, "/issue_type"),
        b(x, "/confidential").unwrap_or(false),
        i(x, "/author/id"),
        i(x, "/milestone/id"),
        s(x, "/due_date"),
        i(x, "/weight"),
        i(x, "/user_notes_count"),
        s(x, "/created_at"),
        s(x, "/updated_at"),
        s(x, "/closed_at"),
        i(x, "/closed_by/id"),
        s(x, "/web_url"),
        x.to_string(),
        now()
    ])?;
    conn.execute("DELETE FROM issue_labels WHERE issue_id = ?1", [id])?;
    conn.execute("DELETE FROM issue_assignees WHERE issue_id = ?1", [id])?;
    for l in label_names(x) {
        conn.execute(
            "INSERT OR IGNORE INTO issue_labels (issue_id, label) VALUES (?1, ?2)",
            params![id, l],
        )?;
    }
    for u in ids_of(x, "/assignees") {
        conn.execute(
            "INSERT OR IGNORE INTO issue_assignees (issue_id, user_id) VALUES (?1, ?2)",
            params![id, u],
        )?;
    }
    Ok(Upserted {
        id,
        iid: i(x, "/iid").unwrap_or_default(),
        changed,
        open: s(x, "/state").as_deref() == Some("opened"),
    })
}

/// Replace all discussions (and their notes) of one MR or issue.
pub fn replace_discussions(
    conn: &Connection,
    kind: Noteable,
    iid: i64,
    discussions: &[Value],
) -> Result<()> {
    let ts = now();
    conn.execute(
        "DELETE FROM discussions WHERE noteable_type = ?1 AND noteable_iid = ?2",
        params![kind.as_str(), iid],
    )?;
    let mut disc = conn.prepare_cached(
        "INSERT OR REPLACE INTO discussions (id, noteable_type, noteable_iid, individual_note, position, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut note = conn.prepare_cached(
        "INSERT OR REPLACE INTO notes (id, discussion_id, noteable_type, noteable_iid, position, author_id, body,
             system, internal, type, resolvable, resolved, resolved_by_id, created_at, updated_at, diff_position,
             raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    )?;
    for (pos, d) in discussions.iter().enumerate() {
        let did = s(d, "/id").unwrap_or_default();
        disc.execute(params![
            did,
            kind.as_str(),
            iid,
            b(d, "/individual_note").unwrap_or(false),
            pos as i64,
            d.to_string(),
            ts
        ])?;
        for (npos, n) in arr(d, "/notes").iter().enumerate() {
            note.execute(params![
                i(n, "/id"),
                did,
                kind.as_str(),
                iid,
                npos as i64,
                i(n, "/author/id"),
                s(n, "/body").unwrap_or_default(),
                b(n, "/system").unwrap_or(false),
                b(n, "/internal")
                    .or_else(|| b(n, "/confidential"))
                    .unwrap_or(false),
                s(n, "/type"),
                b(n, "/resolvable").unwrap_or(false),
                b(n, "/resolved"),
                i(n, "/resolved_by/id"),
                s(n, "/created_at"),
                s(n, "/updated_at"),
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
    conn.execute(
        &format!("UPDATE {table} SET discussions_synced_at = ?1 WHERE iid = ?2"),
        params![ts, iid],
    )?;
    Ok(())
}

pub fn upsert_approvals(conn: &Connection, mr_id: i64, x: &Value) -> Result<()> {
    let approved_by: Vec<String> = arr(x, "/approved_by")
        .iter()
        .filter_map(|a| s(a, "/user/username"))
        .collect();
    conn.execute(
        "INSERT OR REPLACE INTO mr_approvals (mr_id, approved, approved_by, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            mr_id,
            b(x, "/approved"),
            serde_json::to_string(&approved_by).unwrap_or_default(),
            x.to_string(),
            now()
        ],
    )?;
    Ok(())
}

pub fn upsert_pipeline(conn: &Connection, x: &Value, is_child: bool) -> Result<()> {
    conn.prepare_cached(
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
        i(x, "/id"),
        i(x, "/iid"),
        s(x, "/sha"),
        s(x, "/ref"),
        s(x, "/status"),
        s(x, "/source"),
        s(x, "/name"),
        i(x, "/user/id"),
        s(x, "/created_at"),
        s(x, "/updated_at"),
        s(x, "/started_at"),
        s(x, "/finished_at"),
        i(x, "/duration"),
        f(x, "/queued_duration"),
        is_child,
        s(x, "/web_url"),
        x.to_string(),
        now()
    ])?;
    Ok(())
}

/// Replace the jobs of one kind (`build` or `bridge`) of a pipeline, with artifact metadata.
pub fn replace_jobs(conn: &Connection, pipeline_id: i64, kind: &str, jobs: &[Value]) -> Result<()> {
    let ts = now();
    conn.execute(
        "DELETE FROM jobs WHERE pipeline_id = ?1 AND kind = ?2",
        params![pipeline_id, kind],
    )?;
    let mut job = conn.prepare_cached(
        "INSERT OR REPLACE INTO jobs (id, pipeline_id, kind, name, stage, status, ref, tag, allow_failure, retried,
             failure_reason, created_at, started_at, finished_at, erased_at, duration, queued_duration, runner_id,
             user_id, artifacts_size, artifacts_expire_at, downstream_pipeline_id, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24)",
    )?;
    let mut art = conn.prepare_cached(
        "INSERT OR REPLACE INTO job_artifacts (job_id, file_type, filename, file_format, size)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for x in jobs {
        let artifacts = arr(x, "/artifacts");
        let size: i64 = artifacts.iter().filter_map(|a| i(a, "/size")).sum();
        job.execute(params![
            i(x, "/id"),
            pipeline_id,
            kind,
            s(x, "/name").unwrap_or_default(),
            s(x, "/stage"),
            s(x, "/status"),
            s(x, "/ref"),
            b(x, "/tag"),
            b(x, "/allow_failure"),
            b(x, "/retried"),
            s(x, "/failure_reason"),
            s(x, "/created_at"),
            s(x, "/started_at"),
            s(x, "/finished_at"),
            s(x, "/erased_at"),
            f(x, "/duration"),
            f(x, "/queued_duration"),
            i(x, "/runner/id"),
            i(x, "/user/id"),
            size,
            s(x, "/artifacts_expire_at"),
            i(x, "/downstream_pipeline/id"),
            x.to_string(),
            ts
        ])?;
        let job_id = i(x, "/id");
        for a in artifacts {
            art.execute(params![
                job_id,
                s(a, "/file_type").unwrap_or_default(),
                s(a, "/filename").unwrap_or_default(),
                s(a, "/file_format"),
                i(a, "/size")
            ])?;
        }
    }
    Ok(())
}

pub fn upsert_deployment(conn: &Connection, x: &Value) -> Result<()> {
    conn.prepare_cached(
        "INSERT OR REPLACE INTO deployments (id, iid, ref, sha, status, environment_name, deployable_id, user_id,
             created_at, updated_at, finished_at, raw, synced_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?
    .execute(params![
        i(x, "/id"),
        i(x, "/iid"),
        s(x, "/ref"),
        s(x, "/sha"),
        s(x, "/status"),
        s(x, "/environment/name"),
        i(x, "/deployable/id"),
        i(x, "/user/id"),
        s(x, "/created_at"),
        s(x, "/updated_at"),
        s(x, "/finished_at").or_else(|| s(x, "/deployable/finished_at")),
        x.to_string(),
        now()
    ])?;
    Ok(())
}

/// Replace the resource events of one kind (`label`, `state`, `milestone`) of an MR/issue.
pub fn upsert_resource_events(
    conn: &Connection,
    kind: &str,
    noteable: Noteable,
    iid: i64,
    events: &[Value],
) -> Result<()> {
    let mut stmt = conn.prepare_cached(
        "INSERT OR REPLACE INTO resource_events (kind, id, noteable_type, noteable_iid, user_id, created_at, raw)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for e in events {
        stmt.execute(params![
            kind,
            i(e, "/id"),
            noteable.as_str(),
            iid,
            i(e, "/user/id"),
            s(e, "/created_at"),
            e.to_string()
        ])?;
    }
    Ok(())
}

/// Mark rows of `table` whose `iid` is not in `present` as deleted; returns how many.
pub fn mark_missing_deleted(conn: &Connection, table: &str, present: &[i64]) -> Result<usize> {
    conn.execute_batch("CREATE TEMP TABLE IF NOT EXISTS present_iids (iid INTEGER PRIMARY KEY); DELETE FROM present_iids;")?;
    {
        let mut ins =
            conn.prepare_cached("INSERT OR IGNORE INTO present_iids (iid) VALUES (?1)")?;
        for iid in present {
            ins.execute([iid])?;
        }
    }
    let n = conn.execute(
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
            .conn()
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
            .conn()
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
        self.conn().execute(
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
        self.conn().execute(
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
        let mut stmt = self.conn().prepare(&format!(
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
        let mut stmt = self.conn().prepare(&format!(
            "SELECT id, iid FROM {table} WHERE deleted_at IS NULL ORDER BY iid"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn record_blob(&self, kind: &str, ref_id: i64, path: &str, size: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO blobs (kind, ref_id, path, size, downloaded_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![kind, ref_id, path, size, now()],
        )?;
        Ok(())
    }

    pub fn blob_size(&self, kind: &str, ref_id: i64) -> Result<Option<i64>> {
        Ok(self
            .conn()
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
            .conn()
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
        let u = upsert_mr(st.conn(), &mr).unwrap();
        assert!(u.changed && u.open);
        assert!(!upsert_mr(st.conn(), &mr).unwrap().changed);
        let mut mr2 = mr.clone();
        mr2["user_notes_count"] = json!(2);
        assert!(upsert_mr(st.conn(), &mr2).unwrap().changed);
        assert_eq!(st.count("mr_labels").unwrap(), 2);
        assert_eq!(st.count("mr_assignees").unwrap(), 1);
        assert_eq!(
            mark_missing_deleted(st.conn(), "merge_requests", &[]).unwrap(),
            1
        );
        // A deleted row counts as changed when it reappears.
        assert!(upsert_mr(st.conn(), &mr2).unwrap().changed);
    }

    #[test]
    fn variables_drop_values_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let st = Store::open(&dir.path().join("db")).unwrap();
        let vars =
            [json!({"key": "K", "value": "secret", "environment_scope": "*", "masked": true})];
        replace_variables(st.conn(), &vars, false).unwrap();
        let (value, raw): (Option<String>, String) = st
            .conn()
            .query_row("SELECT value, raw FROM ci_variables", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(value, None);
        assert!(!raw.contains("secret"));
        replace_variables(st.conn(), &vars, true).unwrap();
        let value: Option<String> = st
            .conn()
            .query_row("SELECT value FROM ci_variables", [], |r| r.get(0))
            .unwrap();
        assert_eq!(value.as_deref(), Some("secret"));
    }

    #[test]
    fn watermarks() {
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
