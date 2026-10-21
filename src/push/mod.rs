//! `gled push`: turn local edits into GitLab API operations (plan 0009, ADR-0009).

pub mod apply;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::api::Client;
use crate::api::endpoints::write::{self as w, Owner};
use crate::changes::{self, Change, ListChange};
use crate::doc::{self, Document, wiki};
use crate::status::{self, Entry};
use crate::store::{DocRow, Store};

/// One API operation.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    Update {
        params: Value,
    },
    EditNote {
        discussion: String,
        note: i64,
        body: String,
    },
    Reply {
        discussion: String,
        body: String,
    },
    Note {
        body: String,
    },
    Resolve {
        discussion: String,
        resolved: bool,
    },
    Merge {
        params: Value,
    },
    Create {
        params: Value,
    },
    WikiCreate {
        slug: String,
        format: String,
        content: String,
    },
    WikiUpdate {
        slug: String,
        content: String,
    },
    WikiDelete {
        slug: String,
    },
    LabelCreate {
        params: Value,
    },
    LabelUpdate {
        id: i64,
        name: String,
        params: Value,
    },
    LabelDelete {
        id: i64,
        name: String,
    },
    MilestoneCreate {
        params: Value,
    },
    MilestoneUpdate {
        id: i64,
        title: String,
        params: Value,
    },
    MilestoneDelete {
        id: i64,
        title: String,
    },
}

/// Operations that need explicit consent (ADR-0009).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Danger {
    Merge,
    Delete,
}

fn short_id(s: &str) -> &str {
    &s[..s.len().min(8)]
}

impl Op {
    pub fn danger(&self) -> Option<Danger> {
        match self {
            Op::Merge { .. } => Some(Danger::Merge),
            Op::WikiDelete { .. } | Op::LabelDelete { .. } | Op::MilestoneDelete { .. } => {
                Some(Danger::Delete)
            }
            _ => None,
        }
    }

    /// Human description for the plan.
    pub fn describe(&self) -> String {
        let keys = |p: &Value| -> String {
            p.as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        };
        match self {
            Op::Update { params } => format!("update {}", keys(params)),
            Op::EditNote { note, .. } => format!("edit your comment {note}"),
            Op::Reply { discussion, .. } => format!("reply to thread {}", short_id(discussion)),
            Op::Note { .. } => "add a new comment".into(),
            Op::Resolve {
                discussion,
                resolved,
            } => format!(
                "{} thread {}",
                if *resolved { "resolve" } else { "unresolve" },
                short_id(discussion)
            ),
            Op::Merge { params } => format!(
                "MERGE{}",
                if params.get("squash") == Some(&Value::Bool(true)) {
                    " (squash)"
                } else {
                    ""
                }
            ),
            Op::Create { params } => format!(
                "create {:?}",
                params
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            ),
            Op::WikiCreate { slug, .. } => format!("create wiki page {slug:?}"),
            Op::WikiUpdate { slug, .. } => format!("update wiki page {slug:?}"),
            Op::WikiDelete { slug } => format!("DELETE wiki page {slug:?}"),
            Op::LabelCreate { params } => format!(
                "create label {:?}",
                params["name"].as_str().unwrap_or_default()
            ),
            Op::LabelUpdate { name, params, .. } => {
                format!("update label {name:?}: {}", keys(params))
            }
            Op::LabelDelete { name, .. } => format!("DELETE label {name:?}"),
            Op::MilestoneCreate { params } => format!(
                "create milestone {:?}",
                params["title"].as_str().unwrap_or_default()
            ),
            Op::MilestoneUpdate { title, params, .. } => {
                format!("update milestone {title:?}: {}", keys(params))
            }
            Op::MilestoneDelete { title, .. } => format!("DELETE milestone {title:?}"),
        }
    }
}

/// What a file plan pushes.
#[derive(Debug, Clone)]
pub enum Payload {
    Doc {
        kind: doc::Kind,
        iid: i64,
        base: Box<Document>,
        local: Box<Document>,
        row: DocRow,
    },
    New {
        kind: doc::Kind,
        local: Box<Document>,
    },
    Wiki {
        slug: String,
        format: String,
        base: Option<String>,
        /// `None`: deleted locally.
        content: Option<String>,
        row: Option<DocRow>,
    },
    List {
        labels: bool,
        /// Base entries (JSON of `LabelEntry`/`MilestoneEntry`).
        base: Value,
        row: DocRow,
    },
    None,
}

/// The plan for one file.
#[derive(Debug, Clone, Serialize)]
pub struct FilePlan {
    pub path: String,
    pub kind: String,
    pub ops: Vec<Op>,
    pub warnings: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    #[serde(skip)]
    pub payload: Payload,
}

impl FilePlan {
    fn new(path: &str, kind: &str) -> Self {
        Self {
            path: path.to_string(),
            kind: kind.to_string(),
            ops: Vec::new(),
            warnings: Vec::new(),
            blocked: None,
            payload: Payload::None,
        }
    }

    fn block(mut self, why: impl Into<String>) -> Self {
        self.blocked = Some(why.into());
        self.ops.clear();
        self
    }
}

/// Settings for planning.
pub struct PlanCtx<'a> {
    pub client: &'a Client,
    pub store: &'a Store,
    pub owner: Owner,
    pub me: Option<String>,
    pub enterprise: bool,
    /// `warn` | `block` | `allow` (config `push.quick_actions`).
    pub quick_actions: String,
    pub default_branch: Option<String>,
    users: RefCell<BTreeMap<String, Option<i64>>>,
}

impl<'a> PlanCtx<'a> {
    pub fn new(
        client: &'a Client,
        store: &'a Store,
        owner: Owner,
        me: Option<String>,
        enterprise: bool,
        quick_actions: String,
    ) -> Self {
        let default_branch = store.project_raw().ok().flatten().and_then(|p| {
            p.get("default_branch")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        Self {
            client,
            store,
            owner,
            me,
            enterprise,
            quick_actions,
            default_branch,
            users: RefCell::new(BTreeMap::new()),
        }
    }

    fn pid(&self) -> Option<u64> {
        match self.owner {
            Owner::Project(id) => Some(id),
            Owner::Group(_) => None,
        }
    }

    /// Username -> user id via the users table, then the API.
    async fn user_id(&self, username: &str) -> Result<Option<i64>, crate::api::ApiError> {
        if let Some(cached) = self.users.borrow().get(username) {
            return Ok(*cached);
        }
        let local: Option<i64> = self
            .store
            .conn()
            .query_row(
                "SELECT id FROM users WHERE username = ?1",
                [username],
                |r| r.get(0),
            )
            .ok();
        let id = match local {
            Some(id) => Some(id),
            None => {
                let found = self.client.send(&w::user_by_username(username)).await?.body;
                found
                    .as_array()
                    .and_then(|a| a.iter().find(|u| u["username"] == username))
                    .and_then(|u| u["id"].as_i64())
            }
        };
        self.users.borrow_mut().insert(username.to_string(), id);
        Ok(id)
    }

    async fn user_ids(&self, names: &[String]) -> Result<Vec<i64>, String> {
        let mut ids = Vec::new();
        for n in names {
            match self.user_id(n).await {
                Ok(Some(id)) => ids.push(id),
                Ok(None) => return Err(format!("unknown user @{n}")),
                Err(e) => return Err(format!("cannot look up @{n}: {e}")),
            }
        }
        Ok(ids)
    }

    /// Milestone title -> global id (project milestones first).
    fn milestone_id(&self, title: &str) -> Option<i64> {
        self.store
            .conn()
            .query_row(
                "SELECT id FROM milestones WHERE title = ?1 ORDER BY project_id IS NULL, id LIMIT 1",
                [title],
                |r| r.get(0),
            )
            .ok()
    }

    fn known_labels(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        if let Ok(mut stmt) = self.store.conn().prepare("SELECT name FROM labels")
            && let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0))
        {
            out.extend(rows.flatten());
        }
        out
    }

    fn quick_action_check(&self, plan: &mut FilePlan, what: &str, text: &str) {
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                t.starts_with('/') && t.chars().nth(1).is_some_and(|c| c.is_ascii_alphabetic())
            })
            .collect();
        if lines.is_empty() || self.quick_actions == "allow" {
            return;
        }
        let msg = format!(
            "{what} contains GitLab quick action(s) that will run: {}",
            lines
                .iter()
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join(", ")
        );
        if self.quick_actions == "block" {
            plan.blocked
                .get_or_insert(format!("{msg} (push.quick_actions=block)"));
        } else {
            plan.warnings.push(msg);
        }
    }
}

/// Title as GitLab stores it (draft prefix restored).
pub fn api_title(d: &Document) -> String {
    if d.kind() == doc::Kind::Mr && d.draft {
        format!("Draft: {}", d.title)
    } else {
        d.title.clone()
    }
}

fn kind_name(k: doc::Kind) -> &'static str {
    match k {
        doc::Kind::Mr => "mr",
        doc::Kind::Issue => "issue",
    }
}

/// Plan everything that changed in a workspace (optionally only `paths`, workspace-relative).
pub async fn plan_workspace(
    ctx: &PlanCtx<'_>,
    root: &Path,
    only: Option<&BTreeSet<String>>,
) -> Result<Vec<FilePlan>, crate::store::StoreError> {
    let entries = status::local_status(root, ctx.store, ctx.me.as_deref())?;
    let mut plans = Vec::new();
    for e in entries {
        if only.is_some_and(|o| !o.contains(&e.path)) {
            continue;
        }
        let plan = plan_entry(ctx, root, &e).await?;
        if plan.ops.is_empty() && plan.blocked.is_none() && plan.warnings.is_empty() {
            continue;
        }
        plans.push(plan);
    }
    Ok(plans)
}

async fn plan_entry(
    ctx: &PlanCtx<'_>,
    root: &Path,
    e: &Entry,
) -> Result<FilePlan, crate::store::StoreError> {
    let plan = FilePlan::new(&e.path, &e.kind);
    match (e.code, e.kind.as_str()) {
        ('!', _) => return Ok(plan.block(format!("invalid file: {}", e.summary))),
        ('C', _) => {
            return Ok(plan.block(format!(
                "unresolved conflicts ({}); edit the file first",
                e.summary
            )));
        }
        ('D', "mr" | "issue") => {
            let mut p = plan;
            p.warnings.push("file deleted locally; nothing to push (MRs and issues cannot be deleted from a file). `gled restore` brings it back".into());
            return Ok(p);
        }
        ('D', "labels" | "milestones") => {
            let mut p = plan;
            p.warnings.push(format!("{} was deleted; nothing to push (it is not a request to delete everything). `gled restore` brings it back", e.path));
            return Ok(p);
        }
        _ => {}
    }
    let text = std::fs::read_to_string(root.join(&e.path)).ok();
    match e.kind.as_str() {
        "mr" | "issue" => {
            let kind = if e.kind == "mr" {
                doc::Kind::Mr
            } else {
                doc::Kind::Issue
            };
            let Some(text) = text else { return Ok(plan) };
            let local = match doc::parse(kind, &text) {
                Ok(d) => d,
                Err(err) => return Ok(plan.block(format!("invalid file: {err}"))),
            };
            if e.code == 'A' {
                return Ok(plan_new(ctx, plan, kind, local).await);
            }
            let Some(row) = ctx.store.doc_by_path(&e.path)? else {
                return Ok(plan);
            };
            let Ok(base) = serde_json::from_str::<Document>(&row.base) else {
                return Ok(plan.block("the stored base is unreadable; run `gled pull --full`"));
            };
            Ok(plan_doc(ctx, plan, kind, base, local, row).await)
        }
        "wiki" => Ok(plan_wiki(ctx, plan, e, text)?),
        "labels" | "milestones" => {
            let Some(row) = ctx.store.doc_by_path(&e.path)? else {
                return Ok(plan);
            };
            Ok(plan_list(plan, e, row))
        }
        _ => Ok(plan),
    }
}

async fn plan_doc(
    ctx: &PlanCtx<'_>,
    mut plan: FilePlan,
    kind: doc::Kind,
    base: Document,
    local: Document,
    row: DocRow,
) -> FilePlan {
    let iid = base.iid.unwrap_or_default();
    let changes = changes::doc_changes(&base, &local, ctx.me.as_deref());
    let mut params = Map::new();
    let (mut edits, mut replies, mut notes, mut resolves) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut merge = false;
    let mut title_changed = false;
    for c in &changes {
        match c {
            Change::Field {
                field: "title" | "draft",
                ..
            } => title_changed = true,
            Change::Field {
                field: "state",
                from,
                to,
            } => {
                let (from, to) = (from.as_str().unwrap_or(""), to.as_str().unwrap_or(""));
                match (kind, from, to) {
                    (_, "merged", _) => {
                        return plan.block("a merged merge request cannot be closed or reopened");
                    }
                    (doc::Kind::Issue, _, "merged") => {
                        return plan.block("issues cannot be merged; use state: closed");
                    }
                    (doc::Kind::Mr, _, "merged") => merge = true,
                    (_, _, "closed") => {
                        params.insert("state_event".into(), json!("close"));
                    }
                    (_, _, "opened") => {
                        params.insert("state_event".into(), json!("reopen"));
                    }
                    (_, _, other) => return plan.block(format!("unknown state {other:?}")),
                }
            }
            Change::Field {
                field: "source_branch",
                ..
            } => plan.warnings.push(
                "source_branch of an existing merge request cannot be changed; ignored".into(),
            ),
            Change::Field {
                field: "milestone", ..
            } => match &local.milestone {
                None => {
                    params.insert("milestone_id".into(), json!(0));
                }
                Some(t) => match ctx.milestone_id(t) {
                    Some(id) => {
                        params.insert("milestone_id".into(), json!(id));
                    }
                    None => {
                        return plan
                            .block(format!("unknown milestone {t:?} (see milestones.yaml)"));
                    }
                },
            },
            Change::Field { field, to, .. } => {
                let key = *field;
                if kind == doc::Kind::Issue
                    && matches!(
                        key,
                        "target_branch" | "squash" | "remove_source_branch" | "draft"
                    )
                {
                    continue;
                }
                params.insert(key.to_string(), to.clone());
            }
            Change::Set {
                field: "labels",
                added,
                removed,
            } => {
                if !added.is_empty() {
                    params.insert("add_labels".into(), json!(added.join(",")));
                    let known = ctx.known_labels();
                    for l in added.iter().filter(|l| !known.contains(*l)) {
                        plan.warnings.push(format!(
                            "label {l:?} does not exist yet; GitLab will create it"
                        ));
                    }
                }
                if !removed.is_empty() {
                    params.insert("remove_labels".into(), json!(removed.join(",")));
                }
            }
            Change::Set {
                field: "assignees", ..
            } => {
                if !ctx.enterprise && local.assignees.len() > 1 {
                    return plan.block("GitLab CE allows only one assignee");
                }
                match ctx.user_ids(&local.assignees).await {
                    Ok(ids) => {
                        params.insert("assignee_ids".into(), json!(ids));
                    }
                    Err(e) => return plan.block(e),
                }
            }
            Change::Set {
                field: "reviewers", ..
            } => match ctx.user_ids(&local.reviewers).await {
                Ok(ids) => {
                    params.insert("reviewer_ids".into(), json!(ids));
                }
                Err(e) => return plan.block(e),
            },
            Change::Set { .. } => {}
            Change::Description { to, .. } => {
                ctx.quick_action_check(&mut plan, "the description", to);
                params.insert("description".into(), json!(to));
            }
            Change::Reply { thread, text } => {
                ctx.quick_action_check(&mut plan, "a reply", text);
                replies.push(Op::Reply {
                    discussion: thread.clone(),
                    body: text.clone(),
                });
            }
            Change::Resolve { thread, resolved } => {
                if kind == doc::Kind::Issue {
                    plan.warnings.push(
                        "issue threads cannot be resolved through the API; checkbox ignored".into(),
                    );
                } else {
                    resolves.push(Op::Resolve {
                        discussion: thread.clone(),
                        resolved: *resolved,
                    });
                }
            }
            Change::EditNote {
                thread,
                note,
                author,
                own,
                to,
                ..
            } => {
                if *own {
                    ctx.quick_action_check(&mut plan, "an edited comment", to);
                    edits.push(Op::EditNote {
                        discussion: thread.clone(),
                        note: *note,
                        body: to.clone(),
                    });
                } else {
                    plan.warnings.push(format!("edit of @{author}'s comment {note} ignored (only your own comments can be edited)"));
                }
            }
            Change::NewComment { text } => {
                ctx.quick_action_check(&mut plan, "a new comment", text);
                notes.push(Op::Note { body: text.clone() });
            }
            Change::MetaEdited => plan
                .warnings
                .push("edits to `meta:` are ignored (read-only)".into()),
        }
    }
    if title_changed {
        params.insert("title".into(), json!(api_title(&local)));
    }
    if !params.is_empty() {
        plan.ops.push(Op::Update {
            params: Value::Object(params),
        });
    }
    plan.ops.extend(edits);
    plan.ops.extend(replies);
    plan.ops.extend(notes);
    plan.ops.extend(resolves);
    if merge {
        let sha = base.meta.as_ref().and_then(|m| m.get("sha")).cloned();
        let mut p = json!({
            "squash": local.squash,
            "should_remove_source_branch": local.remove_source_branch,
        });
        if let Some(sha) = sha {
            p["sha"] = sha;
        }
        plan.ops.push(Op::Merge { params: p });
    }
    if plan.blocked.is_some() {
        plan.ops.clear();
    }
    plan.payload = Payload::Doc {
        kind,
        iid,
        base: Box::new(base),
        local: Box::new(local),
        row,
    };
    plan
}

async fn plan_new(
    ctx: &PlanCtx<'_>,
    mut plan: FilePlan,
    kind: doc::Kind,
    local: Document,
) -> FilePlan {
    plan.kind = format!("new_{}", kind_name(kind));
    if local.title.trim().is_empty() {
        return plan.block("title is empty");
    }
    let mut p = Map::new();
    p.insert("title".into(), json!(api_title(&local)));
    if !local.description.trim().is_empty() {
        ctx.quick_action_check(&mut plan, "the description", &local.description);
        p.insert("description".into(), json!(local.description));
    }
    if !local.labels.is_empty() {
        p.insert("labels".into(), json!(local.labels.join(",")));
        let known = ctx.known_labels();
        for l in local.labels.iter().filter(|l| !known.contains(*l)) {
            plan.warnings.push(format!(
                "label {l:?} does not exist yet; GitLab will create it"
            ));
        }
    }
    if let Some(t) = &local.milestone {
        match ctx.milestone_id(t) {
            Some(id) => {
                p.insert("milestone_id".into(), json!(id));
            }
            None => return plan.block(format!("unknown milestone {t:?}")),
        }
    }
    if !local.assignees.is_empty() {
        if !ctx.enterprise && local.assignees.len() > 1 {
            return plan.block("GitLab CE allows only one assignee");
        }
        match ctx.user_ids(&local.assignees).await {
            Ok(ids) => {
                p.insert("assignee_ids".into(), json!(ids));
            }
            Err(e) => return plan.block(e),
        }
    }
    match kind {
        doc::Kind::Mr => {
            let Some(src) = local.source_branch.clone().filter(|s| !s.trim().is_empty()) else {
                return plan.block("source_branch is required for a new merge request");
            };
            let Some(target) = local
                .target_branch
                .clone()
                .or_else(|| ctx.default_branch.clone())
            else {
                return plan.block("target_branch is required");
            };
            p.insert("source_branch".into(), json!(src));
            p.insert("target_branch".into(), json!(target));
            p.insert("squash".into(), json!(local.squash));
            p.insert(
                "remove_source_branch".into(),
                json!(local.remove_source_branch),
            );
            if !local.reviewers.is_empty() {
                match ctx.user_ids(&local.reviewers).await {
                    Ok(ids) => {
                        p.insert("reviewer_ids".into(), json!(ids));
                    }
                    Err(e) => return plan.block(e),
                }
            }
        }
        doc::Kind::Issue => {
            if local.confidential {
                p.insert("confidential".into(), json!(true));
            }
            if let Some(d) = &local.due_date {
                p.insert("due_date".into(), json!(d));
            }
            if let Some(wt) = local.weight {
                p.insert("weight".into(), json!(wt));
            }
        }
    }
    if local.state != "opened" && !local.state.is_empty() {
        plan.warnings.push(format!(
            "state {:?} is ignored for new items; it is created open",
            local.state
        ));
    }
    plan.ops.push(Op::Create {
        params: Value::Object(p),
    });
    for c in &local.new_comments {
        plan.ops.push(Op::Note { body: c.clone() });
    }
    if plan.blocked.is_some() {
        plan.ops.clear();
    }
    plan.payload = Payload::New {
        kind,
        local: Box::new(local),
    };
    plan
}

fn plan_wiki(
    ctx: &PlanCtx<'_>,
    mut plan: FilePlan,
    e: &Entry,
    text: Option<String>,
) -> Result<FilePlan, crate::store::StoreError> {
    if ctx.pid().is_none() {
        return Ok(plan);
    }
    let row = ctx.store.doc_by_path(&e.path)?;
    let (slug, format) = match (&row, wiki::slug_for(Path::new(&e.path))) {
        (Some(r), Some((_, f))) => (r.key.clone(), f.to_string()),
        (None, Some((s, f))) => (s, f.to_string()),
        (Some(r), None) => (r.key.clone(), "markdown".to_string()),
        (None, None) => return Ok(plan.block("not a wiki page path")),
    };
    let base = row.as_ref().and_then(|r| {
        serde_json::from_str::<Value>(&r.base)
            .ok()?
            .get("content")?
            .as_str()
            .map(str::to_string)
    });
    match (e.code, &text) {
        ('A', Some(t)) => plan.ops.push(Op::WikiCreate {
            slug: slug.clone(),
            format: format.clone(),
            content: t.clone(),
        }),
        ('D', _) => plan.ops.push(Op::WikiDelete { slug: slug.clone() }),
        ('M', Some(t)) => plan.ops.push(Op::WikiUpdate {
            slug: slug.clone(),
            content: t.clone(),
        }),
        _ => {}
    }
    plan.payload = Payload::Wiki {
        slug,
        format,
        base,
        content: text,
        row,
    };
    Ok(plan)
}

fn plan_list(mut plan: FilePlan, e: &Entry, row: DocRow) -> FilePlan {
    let labels = e.kind == "labels";
    for c in &e.list_changes {
        let op = match (labels, c) {
            (true, ListChange::Create { name, entry }) => {
                let mut p =
                    json!({"name": name, "color": entry["color"].as_str().unwrap_or("#6699cc")});
                copy_some(&mut p, entry, &["description", "priority"]);
                Op::LabelCreate { params: p }
            }
            (
                true,
                ListChange::Update {
                    id,
                    name,
                    fields,
                    entry,
                },
            ) => {
                let mut p = Map::new();
                for f in fields {
                    let key = if f == "name" { "new_name" } else { f.as_str() };
                    p.insert(key.to_string(), entry[f.as_str()].clone());
                }
                Op::LabelUpdate {
                    id: *id,
                    name: name.clone(),
                    params: Value::Object(p),
                }
            }
            (true, ListChange::Delete { id, name }) => Op::LabelDelete {
                id: *id,
                name: name.clone(),
            },
            (false, ListChange::Create { name, entry }) => {
                let mut p = json!({"title": name});
                copy_some(&mut p, entry, &["description", "start_date", "due_date"]);
                Op::MilestoneCreate { params: p }
            }
            (
                false,
                ListChange::Update {
                    id,
                    name,
                    fields,
                    entry,
                },
            ) => {
                let mut p = Map::new();
                for f in fields {
                    if f == "state" {
                        let ev = if entry["state"] == "closed" {
                            "close"
                        } else {
                            "activate"
                        };
                        p.insert("state_event".into(), json!(ev));
                    } else {
                        p.insert(f.clone(), entry[f.as_str()].clone());
                    }
                }
                Op::MilestoneUpdate {
                    id: *id,
                    title: name.clone(),
                    params: Value::Object(p),
                }
            }
            (false, ListChange::Delete { id, name }) => Op::MilestoneDelete {
                id: *id,
                title: name.clone(),
            },
        };
        plan.ops.push(op);
    }
    let base: Value = serde_json::from_str(&row.base).unwrap_or(Value::Array(vec![]));
    plan.payload = Payload::List { labels, base, row };
    plan
}

fn copy_some(dst: &mut Value, src: &Value, keys: &[&str]) {
    for k in keys {
        if let Some(v) = src.get(*k).filter(|v| !v.is_null()) {
            dst[*k] = v.clone();
        }
    }
}
