//! Building documents from synced database rows (plan 0007).

use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};

use super::{Document, FORMAT, Kind, Note, Thread, strip_draft_prefix};
use crate::store::{Result, Store};

#[derive(Debug, Clone, Copy, Default)]
pub struct BuildOptions {
    pub system_notes: bool,
}

fn s(v: &Value, ptr: &str) -> Option<String> {
    v.pointer(ptr).and_then(Value::as_str).map(str::to_string)
}
fn b(v: &Value, ptr: &str) -> bool {
    v.pointer(ptr).and_then(Value::as_bool).unwrap_or(false)
}
fn usernames(v: &Value, ptr: &str) -> Vec<String> {
    v.pointer(ptr)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|u| s(u, "/username")).collect())
        .unwrap_or_default()
}
fn labels(v: &Value) -> Vec<String> {
    v.get("labels")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| l.as_str().map(str::to_string).or_else(|| s(l, "/name")))
                .collect()
        })
        .unwrap_or_default()
}

/// `2026-10-19T14:02:11.123Z` -> `2026-10-19 14:02`.
pub fn short_time(ts: &str) -> String {
    ts.get(..16)
        .map(|t| t.replace('T', " "))
        .unwrap_or_else(|| ts.to_string())
}

/// Insert `key: value` into `m` unless the value is null/absent.
fn put(m: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(v) = value.filter(|v| !v.is_null()) {
        m.insert(key.to_string(), v);
    }
}

fn get(v: &Value, ptr: &str) -> Option<Value> {
    v.pointer(ptr).cloned()
}

fn raw_row(store: &Store, table: &str, iid: i64) -> Result<Option<Value>> {
    let raw: Option<String> = store
        .conn()
        .query_row(
            &format!("SELECT raw FROM {table} WHERE iid = ?1 AND deleted_at IS NULL"),
            [iid],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|r| serde_json::from_str(&r).ok()))
}

fn threads(store: &Store, noteable: &str, iid: i64, opts: BuildOptions) -> Result<Vec<Thread>> {
    let mut stmt = store.conn().prepare(
        "SELECT raw FROM discussions WHERE noteable_type = ?1 AND noteable_iid = ?2 ORDER BY position",
    )?;
    let rows = stmt.query_map(rusqlite::params![noteable, iid], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for raw in rows {
        let d: Value = serde_json::from_str(&raw?).unwrap_or(Value::Null);
        let all: Vec<&Value> = d
            .get("notes")
            .and_then(Value::as_array)
            .map(|a| a.iter().collect())
            .unwrap_or_default();
        let notes: Vec<&Value> = all
            .iter()
            .copied()
            .filter(|n| opts.system_notes || !b(n, "/system"))
            .collect();
        let Some(first) = notes.first() else { continue };
        let resolvable_notes: Vec<&&Value> = all.iter().filter(|n| b(n, "/resolvable")).collect();
        let resolvable = !resolvable_notes.is_empty();
        let resolved = resolvable && resolvable_notes.iter().all(|n| b(n, "/resolved"));
        let mut header = format!(
            "{} · {}",
            s(first, "/author/username").unwrap_or_else(|| "unknown".into()),
            short_time(&s(first, "/created_at").unwrap_or_default())
        );
        if let Some(pos) = first.get("position").filter(|p| p.is_object()) {
            let path = s(pos, "/new_path").or_else(|| s(pos, "/old_path"));
            let line = pos
                .get("new_line")
                .and_then(Value::as_i64)
                .or_else(|| pos.get("old_line").and_then(Value::as_i64));
            match (path, line) {
                (Some(p), Some(l)) => header.push_str(&format!(" · {p}:{l}")),
                (Some(p), None) => header.push_str(&format!(" · {p}")),
                _ => {}
            }
        }
        out.push(Thread {
            id: s(&d, "/id").unwrap_or_default(),
            resolvable,
            resolved,
            header,
            notes: notes
                .iter()
                .map(|n| Note {
                    id: n.get("id").and_then(Value::as_i64).unwrap_or_default(),
                    author: s(n, "/author/username").unwrap_or_else(|| "unknown".into()),
                    system: b(n, "/system"),
                    body: super::markers::normalize(&s(n, "/body").unwrap_or_default()),
                })
                .collect(),
            reply: String::new(),
        });
    }
    Ok(out)
}

/// The document of MR `iid`, or `None` if it is not in the database.
pub fn mr_document(store: &Store, iid: i64, opts: BuildOptions) -> Result<Option<Document>> {
    let Some(x) = raw_row(store, "merge_requests", iid)? else {
        return Ok(None);
    };
    let draft = b(&x, "/draft");
    let raw_title = s(&x, "/title").unwrap_or_default();
    let title = if draft {
        strip_draft_prefix(&raw_title).to_string()
    } else {
        raw_title
    };

    let mut meta = Map::new();
    meta.insert("format".into(), json!(FORMAT));
    put(&mut meta, "id", get(&x, "/id"));
    put(&mut meta, "author", get(&x, "/author/username"));
    put(&mut meta, "source_branch", get(&x, "/source_branch"));
    put(&mut meta, "sha", get(&x, "/sha"));
    put(
        &mut meta,
        "detailed_merge_status",
        get(&x, "/detailed_merge_status"),
    );
    put(&mut meta, "has_conflicts", get(&x, "/has_conflicts"));
    if let Some(sha) = s(&x, "/sha") {
        let p: Option<(i64, String)> = store
            .conn()
            .query_row(
                "SELECT id, status FROM pipelines WHERE sha = ?1 ORDER BY id DESC LIMIT 1",
                [&sha],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((id, status)) = p {
            meta.insert("pipeline".into(), json!({"id": id, "status": status}));
        }
    }
    let approvals: Option<(Option<bool>, Option<String>)> = store
        .conn()
        .query_row(
            "SELECT a.approved, a.approved_by FROM mr_approvals a JOIN merge_requests m ON m.id = a.mr_id WHERE m.iid = ?1",
            [iid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((approved, by)) = approvals {
        let by: Vec<String> = by
            .and_then(|b| serde_json::from_str(&b).ok())
            .unwrap_or_default();
        meta.insert(
            "approvals".into(),
            json!({"approved": approved.unwrap_or(false), "approved_by": by}),
        );
    }
    put(&mut meta, "user_notes_count", get(&x, "/user_notes_count"));
    put(&mut meta, "created_at", get(&x, "/created_at"));
    put(&mut meta, "updated_at", get(&x, "/updated_at"));
    put(&mut meta, "merged_at", get(&x, "/merged_at"));
    put(
        &mut meta,
        "merged_by",
        get(&x, "/merge_user/username").or_else(|| get(&x, "/merged_by/username")),
    );
    put(&mut meta, "closed_at", get(&x, "/closed_at"));
    put(&mut meta, "closed_by", get(&x, "/closed_by/username"));
    put(&mut meta, "reference", get(&x, "/references/full"));
    put(&mut meta, "web_url", get(&x, "/web_url"));

    Ok(Some(Document {
        kind: Some(Kind::Mr),
        iid: Some(iid),
        title,
        state: s(&x, "/state").unwrap_or_default(),
        draft,
        target_branch: s(&x, "/target_branch"),
        source_branch: None,
        labels: labels(&x),
        milestone: s(&x, "/milestone/title"),
        assignees: usernames(&x, "/assignees"),
        reviewers: usernames(&x, "/reviewers"),
        squash: b(&x, "/squash"),
        remove_source_branch: b(&x, "/force_remove_source_branch"),
        discussion_locked: b(&x, "/discussion_locked"),
        meta: Some(Value::Object(meta)),
        description: super::markers::normalize(&s(&x, "/description").unwrap_or_default()),
        threads: threads(store, "MergeRequest", iid, opts)?,
        ..Default::default()
    }))
}

/// The document of issue `iid`, or `None` if it is not in the database.
pub fn issue_document(store: &Store, iid: i64, opts: BuildOptions) -> Result<Option<Document>> {
    let Some(x) = raw_row(store, "issues", iid)? else {
        return Ok(None);
    };
    let mut meta = Map::new();
    meta.insert("format".into(), json!(FORMAT));
    put(&mut meta, "id", get(&x, "/id"));
    put(&mut meta, "author", get(&x, "/author/username"));
    put(&mut meta, "issue_type", get(&x, "/issue_type"));
    put(&mut meta, "user_notes_count", get(&x, "/user_notes_count"));
    put(&mut meta, "created_at", get(&x, "/created_at"));
    put(&mut meta, "updated_at", get(&x, "/updated_at"));
    put(&mut meta, "closed_at", get(&x, "/closed_at"));
    put(&mut meta, "closed_by", get(&x, "/closed_by/username"));
    put(&mut meta, "reference", get(&x, "/references/full"));
    put(&mut meta, "web_url", get(&x, "/web_url"));
    Ok(Some(Document {
        kind: Some(Kind::Issue),
        iid: Some(iid),
        title: s(&x, "/title").unwrap_or_default(),
        state: s(&x, "/state").unwrap_or_default(),
        labels: labels(&x),
        milestone: s(&x, "/milestone/title"),
        assignees: usernames(&x, "/assignees"),
        confidential: b(&x, "/confidential"),
        due_date: s(&x, "/due_date"),
        weight: x.get("weight").and_then(Value::as_i64),
        discussion_locked: b(&x, "/discussion_locked"),
        meta: Some(Value::Object(meta)),
        description: super::markers::normalize(&s(&x, "/description").unwrap_or_default()),
        threads: threads(store, "Issue", iid, opts)?,
        ..Default::default()
    }))
}
