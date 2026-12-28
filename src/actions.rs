//! Shared helpers for commands that change one item on GitLab: refresh it into the database and
//! bring the workspace files up to date (PLAN-0012).

use serde_json::Value;

use crate::api::Client;
use crate::api::endpoints::read as ep;
use crate::api::endpoints::write::{self as w, Noteable as WNoteable};
use crate::doc;
use crate::store::Store;
use crate::store::mirror::{self, Noteable};

fn noteable(kind: doc::Kind) -> WNoteable {
    match kind {
        doc::Kind::Mr => WNoteable::MergeRequest,
        doc::Kind::Issue => WNoteable::Issue,
    }
}

/// An MR/issue as fetched from GitLab, ready to be stored.
pub struct FetchedItem {
    pub kind: doc::Kind,
    pub iid: i64,
    pub raw: Value,
    pub discussions: Vec<Value>,
    pub approvals: Option<Value>,
}

/// Fetch one MR/issue with its discussions (and MR approvals). No database access, so it can run
/// in any task.
pub async fn fetch_item(
    client: &Client,
    project_id: u64,
    kind: doc::Kind,
    iid: i64,
) -> Result<FetchedItem, String> {
    let raw = client
        .send(&w::get_item(project_id, noteable(kind), iid))
        .await
        .map_err(|e| e.to_string())?
        .body;
    let discussions = client
        .pager(w::discussions(project_id, noteable(kind), iid))
        .all()
        .await
        .map_err(|e| e.to_string())?;
    let approvals = if kind == doc::Kind::Mr {
        client
            .send(&ep::mr_approvals(project_id, iid))
            .await
            .ok()
            .map(|r| r.body)
    } else {
        None
    };
    Ok(FetchedItem {
        kind,
        iid,
        raw,
        discussions,
        approvals,
    })
}

/// Store a fetched MR/issue (users, item, discussions, approvals) in one transaction.
pub fn store_item(connection: &rusqlite::Connection, f: &FetchedItem) -> crate::store::Result<()> {
    let noteable = match f.kind {
        doc::Kind::Mr => Noteable::MergeRequest,
        doc::Kind::Issue => Noteable::Issue,
    };
    let tx = connection.unchecked_transaction()?;
    let mut users = Vec::new();
    mirror::collect_users(&f.raw, &mut users);
    for d in &f.discussions {
        mirror::collect_users(d, &mut users);
    }
    mirror::upsert_users(&tx, &users)?;
    let up = match f.kind {
        doc::Kind::Mr => mirror::upsert_mr(&tx, &f.raw)?,
        doc::Kind::Issue => mirror::upsert_issue(&tx, &f.raw)?,
    };
    mirror::replace_discussions(&tx, noteable, f.iid, &f.discussions)?;
    if let Some(a) = &f.approvals {
        mirror::upsert_approvals(&tx, up.id, a)?;
    }
    tx.commit()?;
    Ok(())
}

/// Re-fetch one MR/issue (item, discussions, MR approvals) into the database.
pub async fn refresh_item(
    client: &Client,
    store: &Store,
    project_id: u64,
    kind: doc::Kind,
    iid: i64,
) -> Result<(), String> {
    let f = fetch_item(client, project_id, kind, iid).await?;
    store_item(store.connection(), &f).map_err(|e| e.to_string())
}

/// Re-fetch one pipeline with its jobs into the database.
pub async fn refresh_pipeline(
    client: &Client,
    store: &Store,
    project_id: u64,
    id: i64,
    trigger_jobs: bool,
) -> Result<(), String> {
    let detail = client
        .send(&ep::pipeline(project_id, id))
        .await
        .map_err(|e| e.to_string())?
        .body;
    let jobs = client
        .pager(ep::pipeline_jobs(project_id, id))
        .all()
        .await
        .map_err(|e| e.to_string())?;
    let bridges = client
        .pager(ep::pipeline_trigger_jobs(project_id, id, trigger_jobs))
        .all()
        .await
        .unwrap_or_default();
    let run = || -> crate::store::Result<()> {
        let tx = store.connection().unchecked_transaction()?;
        let mut users = Vec::new();
        mirror::collect_users(&detail, &mut users);
        for j in &jobs {
            mirror::collect_users(j, &mut users);
        }
        mirror::upsert_users(&tx, &users)?;
        let is_child = detail.get("source").and_then(Value::as_str) == Some("parent_pipeline");
        mirror::upsert_pipeline(&tx, &detail, is_child)?;
        mirror::replace_jobs(&tx, id, "build", &jobs)?;
        mirror::replace_jobs(&tx, id, "bridge", &bridges)?;
        tx.commit()?;
        Ok(())
    };
    run().map_err(|e| e.to_string())
}
