//! Shared helpers for commands that change one item on GitLab: refresh it into the database and
//! bring the workspace files up to date (plan 0012).

use serde_json::Value;

use crate::api::Client;
use crate::api::endpoints::data as ep;
use crate::api::endpoints::write::{self as w, Noteable as WNoteable};
use crate::doc;
use crate::store::Store;
use crate::store::data::{self, Noteable};

fn wn(k: doc::Kind) -> WNoteable {
    match k {
        doc::Kind::Mr => WNoteable::MergeRequest,
        doc::Kind::Issue => WNoteable::Issue,
    }
}

/// Re-fetch one MR/issue (item, discussions, MR approvals) into the database.
pub async fn refresh_item(
    client: &Client,
    store: &Store,
    pid: u64,
    kind: doc::Kind,
    iid: i64,
) -> Result<(), String> {
    let raw = client
        .send(&w::get_item(pid, wn(kind), iid))
        .await
        .map_err(|e| e.to_string())?
        .body;
    let discussions = client
        .pager(w::discussions(pid, wn(kind), iid))
        .all()
        .await
        .map_err(|e| e.to_string())?;
    let approvals = if kind == doc::Kind::Mr {
        client
            .send(&ep::mr_approvals(pid, iid))
            .await
            .ok()
            .map(|r| r.body)
    } else {
        None
    };
    let noteable = match kind {
        doc::Kind::Mr => Noteable::MergeRequest,
        doc::Kind::Issue => Noteable::Issue,
    };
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
        data::replace_discussions(&tx, noteable, iid, &discussions)?;
        if let Some(a) = &approvals {
            data::upsert_approvals(&tx, up.id, a)?;
        }
        tx.commit()?;
        Ok(())
    };
    run().map_err(|e| e.to_string())
}

/// Re-fetch one pipeline with its jobs into the database.
pub async fn refresh_pipeline(
    client: &Client,
    store: &Store,
    pid: u64,
    id: i64,
    trigger_jobs: bool,
) -> Result<(), String> {
    let detail = client
        .send(&ep::pipeline(pid, id))
        .await
        .map_err(|e| e.to_string())?
        .body;
    let jobs = client
        .pager(ep::pipeline_jobs(pid, id))
        .all()
        .await
        .map_err(|e| e.to_string())?;
    let bridges = client
        .pager(ep::pipeline_trigger_jobs(pid, id, trigger_jobs))
        .all()
        .await
        .unwrap_or_default();
    let run = || -> crate::store::Result<()> {
        let tx = store.conn().unchecked_transaction()?;
        let mut users = Vec::new();
        data::collect_users(&detail, &mut users);
        for j in &jobs {
            data::collect_users(j, &mut users);
        }
        data::upsert_users(&tx, &users)?;
        let is_child = detail.get("source").and_then(Value::as_str) == Some("parent_pipeline");
        data::upsert_pipeline(&tx, &detail, is_child)?;
        data::replace_jobs(&tx, id, "build", &jobs)?;
        data::replace_jobs(&tx, id, "bridge", &bridges)?;
        tx.commit()?;
        Ok(())
    };
    run().map_err(|e| e.to_string())
}
