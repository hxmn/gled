//! Executing push plans: freshness checks, operations, refresh and rewrite (plan 0009).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use super::{FilePlan, Op, Payload};
use crate::api::endpoints::write::{self as w, Noteable as WNoteable, Owner};
use crate::api::{ApiError, Client, Request};
use crate::doc::build::{self, BuildOptions};
use crate::doc::{self, Document, lists, wiki};
use crate::files::{hash, state_dir, write_atomic};
use crate::store::data::{self, Noteable};
use crate::store::{DocRow, Store};

#[derive(Debug, Clone, Serialize)]
pub struct OpResult {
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
    pub ops: Vec<OpResult>,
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

pub struct ApplyCtx<'a> {
    pub client: &'a Client,
    pub store: &'a Store,
    pub root: &'a Path,
    pub owner: Owner,
    pub build: BuildOptions,
}

impl ApplyCtx<'_> {
    fn pid(&self) -> u64 {
        match self.owner {
            Owner::Project(id) => id,
            Owner::Group(id) => id,
        }
    }

    fn oplog(&self, entity: &str, req: &Request, desc: &str, result: &str) {
        let _ = self.store.conn().execute(
            "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, 'push', ?2, ?3, ?4)",
            rusqlite::params![
                jiff::Timestamp::now().to_string(),
                entity,
                format!("{} {desc}", req.method),
                result
            ],
        );
    }

    async fn send(&self, entity: &str, desc: &str, req: Request) -> Result<Value, ApiError> {
        match self.client.send(&req).await {
            Ok(r) => {
                self.oplog(entity, &req, desc, "ok");
                Ok(r.body)
            }
            Err(e) => {
                self.oplog(entity, &req, desc, &format!("error: {e}"));
                Err(e)
            }
        }
    }
}

fn wn(k: doc::Kind) -> WNoteable {
    match k {
        doc::Kind::Mr => WNoteable::MergeRequest,
        doc::Kind::Issue => WNoteable::Issue,
    }
}

fn dn(k: doc::Kind) -> Noteable {
    match k {
        doc::Kind::Mr => Noteable::MergeRequest,
        doc::Kind::Issue => Noteable::Issue,
    }
}

fn kind_key(k: doc::Kind) -> &'static str {
    match k {
        doc::Kind::Mr => "mr",
        doc::Kind::Issue => "issue",
    }
}

/// Execute every runnable plan, in order.
pub async fn execute(ctx: &ApplyCtx<'_>, plans: &[FilePlan]) -> PushReport {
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
            } => apply_doc(ctx, plan, *kind, *iid, base, local, row).await,
            Payload::New { kind, local } => apply_new(ctx, plan, *kind, local).await,
            Payload::Wiki {
                slug,
                format,
                base,
                row,
                ..
            } => apply_wiki(ctx, plan, slug, format, base.as_deref(), row.as_ref()).await,
            Payload::List { labels, base, row } => apply_list(ctx, plan, *labels, base, row).await,
            Payload::None => continue,
        };
        report.files.push(res);
    }
    report
}

/// Refetch an MR/issue (item, discussions, approvals) into the DB and rebuild its document.
async fn refresh_item(ctx: &ApplyCtx<'_>, kind: doc::Kind, iid: i64) -> Result<Document, String> {
    let pid = ctx.pid();
    let raw = ctx
        .client
        .send(&w::get_item(pid, wn(kind), iid))
        .await
        .map_err(|e| e.to_string())?
        .body;
    let discussions = ctx
        .client
        .pager(w::discussions(pid, wn(kind), iid))
        .all()
        .await
        .map_err(|e| e.to_string())?;
    let approvals = if kind == doc::Kind::Mr {
        ctx.client
            .send(&crate::api::endpoints::data::mr_approvals(pid, iid))
            .await
            .ok()
            .map(|r| r.body)
    } else {
        None
    };
    let store = ctx.store;
    let run = || -> crate::store::Result<()> {
        let tx = store.conn().unchecked_transaction()?;
        let mut users = Vec::new();
        data::collect_users(&raw, &mut users);
        for d in &discussions {
            data::collect_users(d, &mut users);
        }
        data::upsert_users(&tx, &users)?;
        let up = match kind {
            doc::Kind::Mr => data::upsert_mr(&tx, &raw)?,
            doc::Kind::Issue => data::upsert_issue(&tx, &raw)?,
        };
        data::replace_discussions(&tx, dn(kind), iid, &discussions)?;
        if let Some(a) = &approvals {
            data::upsert_approvals(&tx, up.id, a)?;
        }
        tx.commit()?;
        Ok(())
    };
    run().map_err(|e| e.to_string())?;
    let d = match kind {
        doc::Kind::Mr => build::mr_document(store, iid, ctx.build),
        doc::Kind::Issue => build::issue_document(store, iid, ctx.build),
    };
    d.map_err(|e| e.to_string())?
        .ok_or_else(|| "item vanished after the push".to_string())
}

/// What did not go through, to put back into the rewritten file.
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

/// Write the rebuilt document; the index base becomes the fresh remote state and the hash the
/// pure remote render (so leftovers stay "local changes").
fn write_doc(
    ctx: &ApplyCtx<'_>,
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
    write_atomic(&ctx.root.join(&rel), &text).map_err(|e| e.to_string())?;
    if let Some(old) = old_path
        && old != rel_s
    {
        let _ = std::fs::remove_file(ctx.root.join(old));
    }
    let base = serde_json::to_string(fresh).map_err(|e| e.to_string())?;
    ctx.store
        .doc_put(&DocRow {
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

fn norm(s: &str) -> String {
    doc::markers::normalize(s)
}

#[allow(clippy::too_many_arguments)]
async fn apply_doc(
    ctx: &ApplyCtx<'_>,
    plan: &FilePlan,
    kind: doc::Kind,
    iid: i64,
    base: &Document,
    local: &Document,
    row: &DocRow,
) -> FileResult {
    let pid = ctx.pid();
    let entity = format!("{}{iid}", if kind == doc::Kind::Mr { "!" } else { "#" });

    // Freshness (ADR-0008, ADR-0015).
    let remote = match ctx.client.send(&w::get_item(pid, wn(kind), iid)).await {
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
            Op::EditNote { .. } | Op::Resolve { .. } | Op::Reply { .. }
        )
    });
    if note_ops {
        let discussions = match ctx
            .client
            .pager(w::discussions(pid, wn(kind), iid))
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
                Op::Reply { discussion, .. } => find(discussion).is_none(),
                Op::Resolve { discussion, .. } => {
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
                Op::EditNote {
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
                        .and_then(|n| n["body"].as_str().map(norm));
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

    // Operations, in plan order.
    let mut res = FileResult::new(&plan.path);
    let mut failed = Failed::default();
    for op in &plan.ops {
        let desc = op.describe();
        if matches!(op, Op::Merge { .. }) && failed.any() {
            failed.merge = true;
            res.ops.push(OpResult {
                op: desc,
                ok: false,
                error: Some("not attempted: earlier operations failed".into()),
            });
            continue;
        }
        let req = match op {
            Op::Update { params } => w::update_item(pid, wn(kind), iid, params.clone()),
            Op::EditNote {
                discussion,
                note,
                body,
            } => w::edit_note(pid, wn(kind), iid, discussion, *note, body),
            Op::Reply { discussion, body } => w::reply(pid, wn(kind), iid, discussion, body),
            Op::Note { body } => w::create_note(pid, wn(kind), iid, body),
            Op::Resolve {
                discussion,
                resolved,
            } => w::resolve(pid, iid, discussion, *resolved),
            Op::Merge { params } => w::merge(pid, iid, params.clone()),
            _ => continue,
        };
        match ctx.send(&entity, &desc, req).await {
            Ok(_) => res.ops.push(OpResult {
                op: desc,
                ok: true,
                error: None,
            }),
            Err(e) => {
                match op {
                    Op::Update { .. } => failed.fields = true,
                    Op::EditNote { note, .. } => {
                        failed.edits.insert(*note);
                    }
                    Op::Reply { discussion, .. } => {
                        failed.replies.insert(discussion.clone());
                    }
                    Op::Note { body } => failed.comments.push(body.clone()),
                    Op::Resolve { discussion, .. } => {
                        failed.resolves.insert(discussion.clone());
                    }
                    Op::Merge { .. } => failed.merge = true,
                    _ => {}
                }
                res.ops.push(OpResult {
                    op: desc,
                    ok: false,
                    error: Some(e.to_string()),
                });
            }
        }
    }

    // Refresh and rewrite.
    match refresh_item(ctx, kind, iid).await {
        Ok(fresh) => {
            let mut shown = fresh.clone();
            put_back(&mut shown, local, &failed);
            match write_doc(ctx, kind, iid, &fresh, &shown, Some(&row.path)) {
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
    ctx: &ApplyCtx<'_>,
    plan: &FilePlan,
    kind: doc::Kind,
    local: &Document,
) -> FileResult {
    let pid = ctx.pid();
    let mut res = FileResult::new(&plan.path);
    let Some(Op::Create { params }) = plan.ops.first() else {
        return FileResult::failed(&plan.path, "internal: no create operation");
    };
    let desc = plan.ops[0].describe();
    let created = match ctx
        .send(
            &plan.path,
            &desc,
            w::create_item(pid, wn(kind), params.clone()),
        )
        .await
    {
        Ok(v) => v,
        Err(e) => {
            res.ops.push(OpResult {
                op: desc,
                ok: false,
                error: Some(e.to_string()),
            });
            return res.finish();
        }
    };
    res.ops.push(OpResult {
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
        if let Op::Note { body } = op {
            let desc = op.describe();
            match ctx
                .send(&entity, &desc, w::create_note(pid, wn(kind), iid, body))
                .await
            {
                Ok(_) => res.ops.push(OpResult {
                    op: desc,
                    ok: true,
                    error: None,
                }),
                Err(e) => {
                    failed.comments.push(body.clone());
                    res.ops.push(OpResult {
                        op: desc,
                        ok: false,
                        error: Some(e.to_string()),
                    });
                }
            }
        }
    }
    match refresh_item(ctx, kind, iid).await {
        Ok(fresh) => {
            let mut shown = fresh.clone();
            put_back(&mut shown, local, &failed);
            match write_doc(ctx, kind, iid, &fresh, &shown, None) {
                Ok(p) => {
                    let _ = std::fs::remove_file(ctx.root.join(&plan.path));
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
            let _ = std::fs::remove_file(ctx.root.join(&plan.path));
        }
    }
    res.finish()
}

async fn apply_wiki(
    ctx: &ApplyCtx<'_>,
    plan: &FilePlan,
    slug: &str,
    format: &str,
    base: Option<&str>,
    row: Option<&DocRow>,
) -> FileResult {
    let pid = ctx.pid();
    let entity = format!("wiki:{slug}");
    let mut res = FileResult::new(&plan.path);
    let Some(op) = plan.ops.first() else {
        return res;
    };
    // Freshness for updates/deletes.
    if matches!(op, Op::WikiUpdate { .. } | Op::WikiDelete { .. }) {
        match ctx.client.send(&w::wiki_get(pid, slug)).await {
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
            Err(e) if e.is_not_found() && matches!(op, Op::WikiDelete { .. }) => {}
            Err(e) => {
                return FileResult::failed(&plan.path, format!("cannot read the wiki page: {e}"));
            }
        }
    }
    let desc = op.describe();
    let req = match op {
        Op::WikiCreate {
            slug,
            format,
            content,
        } => w::wiki_create(pid, slug, format, content),
        Op::WikiUpdate { slug, content } => w::wiki_update(pid, slug, content),
        Op::WikiDelete { slug } => w::wiki_delete(pid, slug),
        _ => return res,
    };
    let body = match ctx.send(&entity, &desc, req).await {
        Ok(b) => b,
        Err(e) => {
            res.ops.push(OpResult {
                op: desc,
                ok: false,
                error: Some(e.to_string()),
            });
            return res.finish();
        }
    };
    res.ops.push(OpResult {
        op: desc,
        ok: true,
        error: None,
    });
    let store = ctx.store;
    if let Op::WikiDelete { .. } = op {
        let _ = data::delete_wiki_page(store.conn(), slug);
        let _ = store.doc_delete("wiki", slug);
        let _ = crate::files::remove_file(ctx.root, &ctx.root.join(&plan.path));
        return res.finish();
    }
    // Refresh the page (create returns it; for updates read it back).
    let page = match op {
        Op::WikiCreate { .. } => body,
        _ => match ctx.client.send(&w::wiki_get(pid, slug)).await {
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
    let _ = data::upsert_wiki_page(store.conn(), &page);
    let Some(rel) = wiki::path_for(&new_slug, &fmt) else {
        res.message = Some(format!("GitLab returned an unsafe slug {new_slug:?}"));
        return res.finish();
    };
    let rel_s = rel.to_string_lossy().replace('\\', "/");
    if let Err(e) = write_atomic(&ctx.root.join(&rel), &content) {
        res.message = Some(format!("pushed, but writing the file failed: {e}"));
        return res.finish();
    }
    if rel_s != plan.path {
        let _ = std::fs::remove_file(ctx.root.join(&plan.path));
        res.new_path = Some(rel_s.clone());
    }
    if row.is_some_and(|r| r.key != new_slug) {
        let _ = store.doc_delete("wiki", slug);
    }
    let _ = store.doc_put(&DocRow {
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
    ctx: &ApplyCtx<'_>,
    plan: &FilePlan,
    labels: bool,
    base: &Value,
    row: &DocRow,
) -> FileResult {
    let owner = ctx.owner;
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
    // Freshness: touched entries must still match the base.
    let remote = match ctx.client.pager(list_req()).all().await {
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
            Op::LabelUpdate { id, .. }
            | Op::LabelDelete { id, .. }
            | Op::MilestoneUpdate { id, .. }
            | Op::MilestoneDelete { id, .. } => *id,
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
            Op::LabelCreate { params } => w::label_create(owner, params.clone()),
            Op::LabelUpdate { id, params, .. } => w::label_update(owner, *id, params.clone()),
            Op::LabelDelete { id, .. } => w::label_delete(owner, *id),
            Op::MilestoneCreate { params } => w::milestone_create(owner, params.clone()),
            Op::MilestoneUpdate { id, params, .. } => {
                w::milestone_update(owner, *id, params.clone())
            }
            Op::MilestoneDelete { id, .. } => w::milestone_delete(owner, *id),
            _ => continue,
        };
        match ctx.send(what, &desc, req).await {
            Ok(_) => res.ops.push(OpResult {
                op: desc,
                ok: true,
                error: None,
            }),
            Err(e) => res.ops.push(OpResult {
                op: desc,
                ok: false,
                error: Some(e.to_string()),
            }),
        }
    }
    // Refresh the list and rewrite the file (only when everything succeeded; otherwise keep the
    // local file so failed entries are not lost).
    let all_ok = res.ops.iter().all(|o| o.ok);
    match ctx.client.pager(list_req()).all().await {
        Ok(fresh) => {
            let store = ctx.store;
            let project_only = matches!(owner, Owner::Project(_));
            let write = || -> crate::store::Result<(String, String)> {
                if labels {
                    data::replace_labels(store.conn(), &fresh)?;
                    let entries = lists::labels_from_db(store, project_only)?;
                    Ok((
                        lists::render_labels(&entries),
                        serde_json::to_string(&entries).unwrap_or_default(),
                    ))
                } else {
                    data::replace_milestones(store.conn(), &fresh)?;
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
                        let _ = write_atomic(&ctx.root.join(&row.path), &text);
                    }
                    let _ = store.doc_put(&DocRow {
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
