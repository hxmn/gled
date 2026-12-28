//! Executing push plans: freshness checks, operations, refresh and rewrite (PLAN-0009).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use super::{FilePlan, Operation, Payload};
use crate::api::endpoints::write::{self as w, Noteable as WNoteable, Owner};
use crate::api::{ApiError, Client, Request};
use crate::doc::build::{self, BuildOptions};
use crate::doc::{self, Document, lists, wiki};
use crate::files::{hash, state_dir, write_atomic};
use crate::store::mirror;
use crate::store::{DocumentRow, Store};

#[derive(Debug, Clone, Serialize)]
pub struct OperationResult {
    pub op: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Outcome of one file: `pushed`, `partial`, `failed` or `skipped`.
#[derive(Debug, Clone, Serialize)]
pub struct FileResult {
    pub path: String,
    pub status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub ops: Vec<OperationResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_path: Option<String>,
}

impl FileResult {
    fn new(path: &str) -> Self {
        Self {
            path: path.to_string(),
            status: "pushed",
            message: None,
            ops: Vec::new(),
            new_path: None,
        }
    }
    fn skipped(path: &str, why: impl Into<String>) -> Self {
        Self {
            status: "skipped",
            message: Some(why.into()),
            ..Self::new(path)
        }
    }
    fn failed(path: &str, why: impl Into<String>) -> Self {
        Self {
            status: "failed",
            message: Some(why.into()),
            ..Self::new(path)
        }
    }
    fn finish(mut self) -> Self {
        let failed = self.ops.iter().filter(|o| !o.ok).count();
        if failed > 0 {
            self.status = if failed == self.ops.len() {
                "failed"
            } else {
                "partial"
            };
        }
        self
    }
}

#[derive(Debug, Default, Serialize)]
pub struct PushReport {
    pub files: Vec<FileResult>,
}

impl PushReport {
    pub fn any_failed(&self) -> bool {
        self.files
            .iter()
            .any(|f| matches!(f.status, "failed" | "partial"))
    }
    pub fn any_skipped(&self) -> bool {
        self.files.iter().any(|f| f.status == "skipped")
    }
}

pub struct ApplyContext<'a> {
    pub client: &'a Client,
    pub store: &'a Store,
    pub root: &'a Path,
    pub owner: Owner,
    pub build: BuildOptions,
}

impl ApplyContext<'_> {
    fn owner_id(&self) -> u64 {
        match self.owner {
            Owner::Project(id) => id,
            Owner::Group(id) => id,
        }
    }

    fn oplog(&self, entity: &str, request: &Request, description: &str, result: &str) {
        let _ = self.store.connection().execute(
            "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, 'push', ?2, ?3, ?4)",
            rusqlite::params![
                jiff::Timestamp::now().to_string(),
                entity,
                format!("{} {description}", request.method),
                result
            ],
        );
    }

    async fn send(
        &self,
        entity: &str,
        description: &str,
        request: Request,
    ) -> Result<Value, ApiError> {
        match self.client.send(&request).await {
            Ok(r) => {
                self.oplog(entity, &request, description, "ok");
                Ok(r.body)
            }
            Err(e) => {
                self.oplog(entity, &request, description, &format!("error: {e}"));
                Err(e)
            }
        }
    }
}

fn noteable(kind: doc::Kind) -> WNoteable {
    match kind {
        doc::Kind::Mr => WNoteable::MergeRequest,
        doc::Kind::Issue => WNoteable::Issue,
    }
}

fn kind_key(kind: doc::Kind) -> &'static str {
    match kind {
        doc::Kind::Mr => "mr",
        doc::Kind::Issue => "issue",
    }
}

/// Execute every runnable plan, in order.
pub async fn execute(cx: &ApplyContext<'_>, plans: &[FilePlan]) -> PushReport {
    let mut report = PushReport::default();
    for plan in plans {
        if plan.blocked.is_some() || plan.ops.is_empty() {
            continue;
        }
        let res = match &plan.payload {
            Payload::Doc {
                kind,
                iid,
                base,
                local,
                row,
            } => apply_document(cx, plan, *kind, *iid, base, local, row).await,
            Payload::New { kind, local } => apply_new(cx, plan, *kind, local).await,
            Payload::Wiki {
                slug,
                format,
                base,
                row,
                ..
            } => apply_wiki(cx, plan, slug, format, base.as_deref(), row.as_ref()).await,
            Payload::List { labels, base, row } => apply_list(cx, plan, *labels, base, row).await,
            Payload::None => continue,
        };
        report.files.push(res);
    }
    report
}

async fn refresh_item(
    cx: &ApplyContext<'_>,
    kind: doc::Kind,
    iid: i64,
) -> Result<Document, String> {
    crate::actions::refresh_item(cx.client, cx.store, cx.owner_id(), kind, iid).await?;
    let d = match kind {
        doc::Kind::Mr => build::mr_document(cx.store, iid, cx.build),
        doc::Kind::Issue => build::issue_document(cx.store, iid, cx.build),
    };
    d.map_err(|e| e.to_string())?
        .ok_or_else(|| "item vanished after the push".to_string())
}

#[derive(Default)]
struct Failed {
    fields: bool,
    edits: BTreeSet<i64>,
    replies: BTreeSet<String>,
    comments: Vec<String>,
    resolves: BTreeSet<String>,
    merge: bool,
}

impl Failed {
    fn any(&self) -> bool {
        self.fields
            || !self.edits.is_empty()
            || !self.replies.is_empty()
            || !self.comments.is_empty()
            || !self.resolves.is_empty()
    }
}

fn put_back(fresh: &mut Document, local: &Document, f: &Failed) {
    if f.fields {
        let keep = (
            fresh.meta.clone(),
            fresh.threads.clone(),
            fresh.iid,
            fresh.kind,
        );
        let mut d = local.clone();
        d.meta = keep.0;
        d.threads = keep.1;
        d.iid = keep.2;
        d.kind = keep.3;
        d.new_comments.clear();
        d.conflicts = None;
        *fresh = d;
    }
    for t in fresh.threads.iter_mut() {
        let Some(lt) = local.threads.iter().find(|x| x.id == t.id) else {
            continue;
        };
        if f.replies.contains(&t.id) {
            t.reply = lt.reply.clone();
        }
        if f.resolves.contains(&t.id) {
            t.resolved = lt.resolved;
        }
        for n in t.notes.iter_mut() {
            if f.edits.contains(&n.id)
                && let Some(ln) = lt.notes.iter().find(|x| x.id == n.id)
            {
                n.body = ln.body.clone();
            }
        }
    }
    fresh.new_comments = f.comments.clone();
    if f.merge {
        fresh.state = "merged".into();
    }
}

fn write_document(
    cx: &ApplyContext<'_>,
    kind: doc::Kind,
    iid: i64,
    fresh: &Document,
    shown: &Document,
    old_path: Option<&str>,
) -> Result<String, String> {
    let filename = old_path
        .and_then(|p| Path::new(p).file_name())
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{iid}-{}.md", doc::slug(&fresh.title)));
    let rel = PathBuf::from(state_dir(kind, &fresh.state)).join(filename);
    let rel_s = rel.to_string_lossy().replace('\\', "/");
    let text = doc::render(shown);
    write_atomic(&cx.root.join(&rel), &text).map_err(|e| e.to_string())?;
    if let Some(old) = old_path
        && old != rel_s
    {
        let _ = std::fs::remove_file(cx.root.join(old));
    }
    let base = serde_json::to_string(fresh).map_err(|e| e.to_string())?;
    cx.store
        .put_document(&DocumentRow {
            path: rel_s.clone(),
            kind: kind_key(kind).into(),
            key: iid.to_string(),
            base,
            hash: hash(doc::render(fresh).as_bytes()),
            remote_updated_at: fresh
                .meta
                .as_ref()
                .and_then(|m| m.get("updated_at"))
                .and_then(Value::as_str)
                .map(str::to_string),
        })
        .map_err(|e| e.to_string())?;
    Ok(rel_s)
}

fn normalized(text: &str) -> String {
    doc::markers::normalize(text)
}

#[allow(clippy::too_many_arguments)]
async fn apply_document(
    cx: &ApplyContext<'_>,
    plan: &FilePlan,
    kind: doc::Kind,
    iid: i64,
    base: &Document,
    local: &Document,
    row: &DocumentRow,
) -> FileResult {
    let pid = cx.owner_id();
    let entity = format!("{}{iid}", if kind == doc::Kind::Mr { "!" } else { "#" });

    let remote = match cx.client.send(&w::get_item(pid, noteable(kind), iid)).await {
        Ok(r) => r.body,
        Err(e) => return FileResult::failed(&plan.path, format!("cannot read {entity}: {e}")),
    };
    let base_updated = base
        .meta
        .as_ref()
        .and_then(|m| m.get("updated_at"))
        .and_then(Value::as_str);
    if remote.get("updated_at").and_then(Value::as_str) != base_updated {
        return FileResult::skipped(
            &plan.path,
            format!(
                "{entity} changed on GitLab since your last pull; run `gled pull` and push again"
            ),
        );
    }
    let note_ops = plan.ops.iter().any(|o| {
        matches!(
            o,
            Operation::EditNote { .. } | Operation::Resolve { .. } | Operation::Reply { .. }
        )
    });
    if note_ops {
        let discussions = match cx
            .client
            .pager(w::discussions(pid, noteable(kind), iid))
            .all()
            .await
        {
            Ok(d) => d,
            Err(e) => {
                return FileResult::failed(&plan.path, format!("cannot read discussions: {e}"));
            }
        };
        let find = |did: &str| discussions.iter().find(|d| d["id"] == did);
        for op in &plan.ops {
            let stale = match op {
                Operation::Reply { discussion, .. } => find(discussion).is_none(),
                Operation::Resolve { discussion, .. } => {
                    let base_t = base.threads.iter().find(|t| &t.id == discussion);
                    match (find(discussion), base_t) {
                        (Some(d), Some(bt)) => {
                            let notes = d["notes"].as_array().cloned().unwrap_or_default();
                            let res: Vec<&Value> =
                                notes.iter().filter(|n| n["resolvable"] == true).collect();
                            let resolved =
                                !res.is_empty() && res.iter().all(|n| n["resolved"] == true);
                            resolved != bt.resolved
                        }
                        _ => true,
                    }
                }
                Operation::EditNote {
                    discussion, note, ..
                } => {
                    let base_body = base
                        .threads
                        .iter()
                        .flat_map(|t| t.notes.iter())
                        .find(|n| n.id == *note)
                        .map(|n| n.body.clone());
                    let remote_body = find(discussion)
                        .and_then(|d| d["notes"].as_array().cloned())
                        .and_then(|ns| ns.into_iter().find(|n| n["id"] == *note))
                        .and_then(|n| n["body"].as_str().map(normalized));
                    base_body != remote_body
                }
                _ => false,
            };
            if stale {
                return FileResult::skipped(
                    &plan.path,
                    format!(
                        "discussions of {entity} changed on GitLab since your last pull; run `gled pull` and push again"
                    ),
                );
            }
        }
    }

    let mut res = FileResult::new(&plan.path);
    let mut failed = Failed::default();
    for op in &plan.ops {
        let desc = op.describe();
        if matches!(op, Operation::Merge { .. }) && failed.any() {
            failed.merge = true;
            res.ops.push(OperationResult {
                op: desc,
                ok: false,
                error: Some("not attempted: earlier operations failed".into()),
            });
            continue;
        }
        let req = match op {
            Operation::Update { params } => {
                w::update_item(pid, noteable(kind), iid, params.clone())
            }
            Operation::EditNote {
                discussion,
                note,
                body,
            } => w::edit_note(pid, noteable(kind), iid, discussion, *note, body),
            Operation::Reply { discussion, body } => {
                w::reply(pid, noteable(kind), iid, discussion, body)
            }
            Operation::Note { body } => w::create_note(pid, noteable(kind), iid, body),
            Operation::Resolve {
                discussion,
                resolved,
            } => w::resolve(pid, iid, discussion, *resolved),
            Operation::Merge { params } => w::merge(pid, iid, params.clone()),
            _ => continue,
        };
        match cx.send(&entity, &desc, req).await {
            Ok(_) => res.ops.push(OperationResult {
                op: desc,
                ok: true,
                error: None,
            }),
            Err(e) => {
                match op {
                    Operation::Update { .. } => failed.fields = true,
                    Operation::EditNote { note, .. } => {
                        failed.edits.insert(*note);
                    }
                    Operation::Reply { discussion, .. } => {
                        failed.replies.insert(discussion.clone());
                    }
                    Operation::Note { body } => failed.comments.push(body.clone()),
                    Operation::Resolve { discussion, .. } => {
                        failed.resolves.insert(discussion.clone());
                    }
                    Operation::Merge { .. } => failed.merge = true,
                    _ => {}
                }
                res.ops.push(OperationResult {
                    op: desc,
                    ok: false,
                    error: Some(e.to_string()),
                });
            }
        }
    }

    match refresh_item(cx, kind, iid).await {
        Ok(fresh) => {
            let mut shown = fresh.clone();
            put_back(&mut shown, local, &failed);
            match write_document(cx, kind, iid, &fresh, &shown, Some(&row.path)) {
                Ok(p) if p != row.path => res.new_path = Some(p),
                Ok(_) => {}
                Err(e) => {
                    res.message = Some(format!("pushed, but the file could not be rewritten: {e}"))
                }
            }
        }
        Err(e) => {
            res.message = Some(format!(
                "pushed, but refreshing failed ({e}); run `gled pull`"
            ))
        }
    }
    res.finish()
}

async fn apply_new(
    cx: &ApplyContext<'_>,
    plan: &FilePlan,
    kind: doc::Kind,
    local: &Document,
) -> FileResult {
    let pid = cx.owner_id();
    let mut res = FileResult::new(&plan.path);
    let Some(Operation::Create { params }) = plan.ops.first() else {
        return FileResult::failed(&plan.path, "internal: no create operation");
    };
    let desc = plan.ops[0].describe();
    let created = match cx
        .send(
            &plan.path,
            &desc,
            w::create_item(pid, noteable(kind), params.clone()),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            res.ops.push(OperationResult {
                op: desc,
                ok: false,
                error: Some(e.to_string()),
            });
            return res.finish();
        }
    };
    res.ops.push(OperationResult {
        op: desc,
        ok: true,
        error: None,
    });
    let Some(iid) = created.get("iid").and_then(Value::as_i64) else {
        res.message = Some("created, but the response had no iid; run `gled pull`".into());
        return res.finish();
    };
    let entity = format!("{}{iid}", if kind == doc::Kind::Mr { "!" } else { "#" });
    let mut failed = Failed::default();
    for op in &plan.ops[1..] {
        if let Operation::Note { body } = op {
            let desc = op.describe();
            match cx
                .send(
                    &entity,
                    &desc,
                    w::create_note(pid, noteable(kind), iid, body),
                )
                .await
            {
                Ok(_) => res.ops.push(OperationResult {
                    op: desc,
                    ok: true,
                    error: None,
                }),
                Err(e) => {
                    failed.comments.push(body.clone());
                    res.ops.push(OperationResult {
                        op: desc,
                        ok: false,
                        error: Some(e.to_string()),
                    });
                }
            }
        }
    }
    match refresh_item(cx, kind, iid).await {
        Ok(fresh) => {
            let mut shown = fresh.clone();
            put_back(&mut shown, local, &failed);
            match write_document(cx, kind, iid, &fresh, &shown, None) {
                Ok(p) => {
                    let _ = std::fs::remove_file(cx.root.join(&plan.path));
                    res.new_path = Some(p);
                }
                Err(e) => {
                    res.message = Some(format!(
                        "created {entity}, but writing its file failed: {e}"
                    ))
                }
            }
        }
        Err(e) => {
            res.message = Some(format!(
                "created {entity}, but refreshing failed ({e}); run `gled pull`"
            ));
            let _ = std::fs::remove_file(cx.root.join(&plan.path));
        }
    }
    res.finish()
}

async fn apply_wiki(
    cx: &ApplyContext<'_>,
    plan: &FilePlan,
    slug: &str,
    format: &str,
    base: Option<&str>,
    row: Option<&DocumentRow>,
) -> FileResult {
    let pid = cx.owner_id();
    let entity = format!("wiki:{slug}");
    let mut res = FileResult::new(&plan.path);
    let Some(op) = plan.ops.first() else {
        return res;
    };
    if matches!(
        op,
        Operation::WikiUpdate { .. } | Operation::WikiDelete { .. }
    ) {
        match cx.client.send(&w::wiki_get(pid, slug)).await {
            Ok(r) => {
                let remote = r
                    .body
                    .get("content")
                    .and_then(Value::as_str)
                    .map(|c| c.replace("\r\n", "\n"));
                let same = match (remote.as_deref(), base) {
                    (Some(r), Some(b)) => r.trim_end() == b.trim_end(),
                    _ => false,
                };
                if !same {
                    return FileResult::skipped(
                        &plan.path,
                        "the wiki page changed on GitLab since your last pull; run `gled pull`",
                    );
                }
            }
            Err(e) if e.is_not_found() && matches!(op, Operation::WikiDelete { .. }) => {}
            Err(e) => {
                return FileResult::failed(&plan.path, format!("cannot read the wiki page: {e}"));
            }
        }
    }
    let desc = op.describe();
    let req = match op {
        Operation::WikiCreate {
            slug,
            format,
            content,
        } => w::wiki_create(pid, slug, format, content),
        Operation::WikiUpdate { slug, content } => w::wiki_update(pid, slug, content),
        Operation::WikiDelete { slug } => w::wiki_delete(pid, slug),
        _ => return res,
    };
    let body = match cx.send(&entity, &desc, req).await {
        Ok(b) => b,
        Err(e) => {
            res.ops.push(OperationResult {
                op: desc,
                ok: false,
                error: Some(e.to_string()),
            });
            return res.finish();
        }
    };
    res.ops.push(OperationResult {
        op: desc,
        ok: true,
        error: None,
    });
    let store = cx.store;
    if let Operation::WikiDelete { .. } = op {
        let _ = mirror::delete_wiki_page(store.connection(), slug);
        let _ = store.delete_document("wiki", slug);
        let _ = crate::files::remove_file(cx.root, &cx.root.join(&plan.path));
        return res.finish();
    }
    let page = match op {
        Operation::WikiCreate { .. } => body,
        _ => match cx.client.send(&w::wiki_get(pid, slug)).await {
            Ok(r) => r.body,
            Err(e) => {
                res.message = Some(format!(
                    "pushed, but refreshing failed ({e}); run `gled pull`"
                ));
                return res.finish();
            }
        },
    };
    let new_slug = page
        .get("slug")
        .and_then(Value::as_str)
        .unwrap_or(slug)
        .to_string();
    let fmt = page
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or(format)
        .to_string();
    let mut content = page
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    if !content.ends_with('\n') {
        content.push('\n');
    }
    let _ = mirror::upsert_wiki_page(store.connection(), &page);
    let Some(rel) = wiki::path_for(&new_slug, &fmt) else {
        res.message = Some(format!("GitLab returned an unsafe slug {new_slug:?}"));
        return res.finish();
    };
    let rel_s = rel.to_string_lossy().replace('\\', "/");
    if let Err(e) = write_atomic(&cx.root.join(&rel), &content) {
        res.message = Some(format!("pushed, but writing the file failed: {e}"));
        return res.finish();
    }
    if rel_s != plan.path {
        let _ = std::fs::remove_file(cx.root.join(&plan.path));
        res.new_path = Some(rel_s.clone());
    }
    if row.is_some_and(|r| r.key != new_slug) {
        let _ = store.delete_document("wiki", slug);
    }
    let _ = store.put_document(&DocumentRow {
        path: rel_s,
        kind: "wiki".into(),
        key: new_slug,
        base: serde_json::json!({"format": fmt, "content": content}).to_string(),
        hash: hash(content.as_bytes()),
        remote_updated_at: None,
    });
    res.finish()
}

async fn apply_list(
    cx: &ApplyContext<'_>,
    plan: &FilePlan,
    labels: bool,
    base: &Value,
    row: &DocumentRow,
) -> FileResult {
    let owner = cx.owner;
    let what = if labels { "labels" } else { "milestones" };
    let list_req = || {
        if labels {
            w::labels_list(owner)
        } else {
            w::milestones_list(owner)
        }
    };
    let to_entry = |v: &Value| -> Value {
        if labels {
            serde_json::to_value(lists::label_from_json(v)).unwrap_or_default()
        } else {
            serde_json::to_value(lists::milestone_from_json(v)).unwrap_or_default()
        }
    };
    let remote = match cx.client.pager(list_req()).all().await {
        Ok(r) => r,
        Err(e) => return FileResult::failed(&plan.path, format!("cannot read {what}: {e}")),
    };
    let base_by_id = |id: i64| {
        base.as_array()
            .and_then(|a| a.iter().find(|e| e["id"] == id))
            .cloned()
    };
    let remote_by_id = |id: i64| remote.iter().find(|e| e["id"] == id).map(to_entry);
    for op in &plan.ops {
        let id = match op {
            Operation::LabelUpdate { id, .. }
            | Operation::LabelDelete { id, .. }
            | Operation::MilestoneUpdate { id, .. }
            | Operation::MilestoneDelete { id, .. } => *id,
            _ => continue,
        };
        if base_by_id(id) != remote_by_id(id) {
            return FileResult::skipped(
                &plan.path,
                format!("{what} changed on GitLab since your last pull; run `gled pull`"),
            );
        }
    }
    let mut res = FileResult::new(&plan.path);
    for op in &plan.ops {
        let desc = op.describe();
        let req = match op {
            Operation::LabelCreate { params } => w::label_create(owner, params.clone()),
            Operation::LabelUpdate { id, params, .. } => {
                w::label_update(owner, *id, params.clone())
            }
            Operation::LabelDelete { id, .. } => w::label_delete(owner, *id),
            Operation::MilestoneCreate { params } => w::milestone_create(owner, params.clone()),
            Operation::MilestoneUpdate { id, params, .. } => {
                w::milestone_update(owner, *id, params.clone())
            }
            Operation::MilestoneDelete { id, .. } => w::milestone_delete(owner, *id),
            _ => continue,
        };
        match cx.send(what, &desc, req).await {
            Ok(_) => res.ops.push(OperationResult {
                op: desc,
                ok: true,
                error: None,
            }),
            Err(e) => res.ops.push(OperationResult {
                op: desc,
                ok: false,
                error: Some(e.to_string()),
            }),
        }
    }
    // The file is rewritten only if every entry succeeded, or failed edits are lost (ADR-0021).
    let all_ok = res.ops.iter().all(|o| o.ok);
    match cx.client.pager(list_req()).all().await {
        Ok(fresh) => {
            let store = cx.store;
            let project_only = matches!(owner, Owner::Project(_));
            let write = || -> crate::store::Result<(String, String)> {
                if labels {
                    mirror::replace_labels(store.connection(), &fresh)?;
                    let entries = lists::labels_from_db(store, project_only)?;
                    Ok((
                        lists::render_labels(&entries),
                        serde_json::to_string(&entries).unwrap_or_default(),
                    ))
                } else {
                    mirror::replace_milestones(store.connection(), &fresh)?;
                    let entries = lists::milestones_from_db(store, project_only)?;
                    Ok((
                        lists::render_milestones(&entries),
                        serde_json::to_string(&entries).unwrap_or_default(),
                    ))
                }
            };
            match write() {
                Ok((text, base_json)) => {
                    if all_ok {
                        let _ = write_atomic(&cx.root.join(&row.path), &text);
                    }
                    let _ = store.put_document(&DocumentRow {
                        base: base_json,
                        hash: hash(text.as_bytes()),
                        ..row.clone()
                    });
                }
                Err(e) => {
                    res.message = Some(format!(
                        "pushed, but refreshing failed ({e}); run `gled pull`"
                    ))
                }
            }
        }
        Err(e) => {
            res.message = Some(format!(
                "pushed, but refreshing failed ({e}); run `gled pull`"
            ))
        }
    }
    res.finish()
}
