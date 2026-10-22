//! `gled list --remote`: fetch a resource live and load it into an in-memory DB with the same
//! `data::*` functions `pull` uses, so the listing SQL and columns are identical (ADR-0017).

use std::collections::BTreeMap;

use serde_json::Value;
use tokio::task::JoinSet;

use super::Res;
use crate::api::endpoints::data as ep;
use crate::api::endpoints::{groups, projects};
use crate::api::{Client, Request};
use crate::store::{Store, data};

/// Server-side narrowing and the fetch cap.
#[derive(Debug, Clone)]
pub struct Opts {
    /// Stop after this many objects (newest first).
    pub max: usize,
    /// Effective `--state` (MRs, issues).
    pub state: Option<String>,
    pub status: Vec<String>,
    /// `--ref` (sent to the server only when it is not a pattern).
    pub git_ref: Option<String>,
}

/// What `fetch` got.
pub struct Fetched {
    pub items: Vec<Value>,
    /// The cap was reached: older objects are missing.
    pub truncated: bool,
}

/// Fetch pages of `req` until `max` objects.
async fn capped(client: &Client, req: Request, max: usize) -> Result<Fetched, String> {
    let mut pager = client.pager(req);
    let mut items = Vec::new();
    while let Some(page) = pager.next_page().await.map_err(|e| e.to_string())? {
        items.extend(page);
        if items.len() >= max {
            let truncated = items.len() > max
                || pager
                    .next_page()
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|p| !p.is_empty());
            items.truncate(max);
            return Ok(Fetched { items, truncated });
        }
    }
    Ok(Fetched {
        items,
        truncated: false,
    })
}

fn plain(r: &Option<String>) -> Option<&str> {
    r.as_deref().filter(|s| !s.contains(['*', '?', '[']))
}

/// The objects of `res` in project `pid`. `projects` takes the root's group id (or `None` for
/// an instance root, or the project itself when `project` is set).
pub async fn fetch(client: &Client, pid: u64, res: Res, o: &Opts) -> Result<Fetched, String> {
    let single_status = (o.status.len() == 1).then(|| o.status[0].as_str());
    let req = match res {
        Res::Mrs => {
            let state = o
                .state
                .as_deref()
                .filter(|s| !s.contains(','))
                .unwrap_or("all");
            ep::merge_requests(pid, state, None).query("sort", "desc")
        }
        Res::Issues => {
            let state = o
                .state
                .as_deref()
                .filter(|s| !s.contains(','))
                .unwrap_or("all");
            ep::issues(pid, state, None).query("sort", "desc")
        }
        Res::Pipelines => {
            let mut r = ep::pipelines(pid, None, false)
                .query("order_by", "id")
                .query("sort", "desc");
            if let Some(g) = plain(&o.git_ref) {
                r = r.query("ref", g);
            }
            if let Some(s) = single_status {
                r = r.query("status", s);
            }
            r
        }
        Res::Jobs | Res::Artifacts => {
            let mut r = ep::project_jobs(pid);
            if let (Res::Jobs, Some(s)) = (res, single_status) {
                r = r.query("scope[]", s);
            }
            r
        }
        Res::Packages => ep::packages(pid).query("sort", "desc"),
        Res::Deployments => ep::deployments(pid, None)
            .query("order_by", "id")
            .query("sort", "desc"),
        Res::Environments => ep::environments(pid),
        Res::Schedules => ep::schedules(pid),
        Res::Variables => ep::variables(pid),
        Res::Branches => ep::branches(pid),
        Res::Tags => ep::tags(pid),
        Res::Releases => ep::releases(pid),
        Res::Labels => ep::labels(pid),
        Res::Milestones => ep::milestones(pid),
        Res::Members => ep::members_all(pid),
        Res::Wiki => ep::wikis(pid),
        Res::Comments => {
            return Err(
                "comments are only listed from the local database (fetching them takes one request per MR or issue); run `gled pull` and drop --remote".into(),
            );
        }
        Res::Projects => Request::get(format!("projects/{pid}")),
    };
    if res == Res::Projects {
        let one = client.send(&req).await.map_err(|e| e.to_string())?.body;
        return Ok(Fetched {
            items: vec![one],
            truncated: false,
        });
    }
    let mut got = capped(client, req, o.max).await?;
    if res == Res::Packages {
        package_files(client, pid, &mut got.items).await?;
    }
    Ok(got)
}

/// The projects of a group (or every project the token is a member of, for an instance root).
pub async fn fetch_projects(
    client: &Client,
    group: Option<u64>,
    max: usize,
) -> Result<Fetched, String> {
    let pager = match group {
        Some(gid) => groups::projects(client, gid, None),
        None => projects::list(
            client,
            &projects::ListQuery {
                membership: true,
                search: None,
                archived: None,
                keyset: true,
            },
        ),
    };
    let mut items = pager.all().await.map_err(|e| e.to_string())?;
    let truncated = items.len() > max;
    items.truncate(max);
    Ok(Fetched { items, truncated })
}

/// Attach `_files` to packages (their size is the sum), as `pull` does.
async fn package_files(client: &Client, pid: u64, pkgs: &mut [Value]) -> Result<(), String> {
    let mut set = JoinSet::new();
    for (idx, p) in pkgs.iter().enumerate() {
        if let Some(id) = p.get("id").and_then(Value::as_i64) {
            let client = client.clone();
            set.spawn(async move { (idx, client.pager(ep::package_files(pid, id)).all().await) });
        }
    }
    while let Some(r) = set.join_next().await {
        let (idx, files) = r.map_err(|e| e.to_string())?;
        let files = files.map_err(|e| e.to_string())?;
        if let Some(o) = pkgs[idx].as_object_mut() {
            o.insert("_files".into(), Value::Array(files));
        }
    }
    Ok(())
}

/// Load fetched objects into a fresh in-memory DB.
pub fn load(res: Res, items: &[Value]) -> crate::store::Result<Store> {
    let store = Store::in_memory()?;
    let c = store.conn();
    let mut users = Vec::new();
    for v in items {
        data::collect_users(v, &mut users);
    }
    data::upsert_users(c, &users)?;
    match res {
        Res::Mrs => {
            for x in items {
                data::upsert_mr(c, x)?;
            }
        }
        Res::Issues => {
            for x in items {
                data::upsert_issue(c, x)?;
            }
        }
        Res::Pipelines => {
            for x in items {
                data::upsert_pipeline(c, x, false)?;
            }
        }
        Res::Jobs | Res::Artifacts => {
            let mut by_pipeline: BTreeMap<i64, (Value, Vec<Value>)> = BTreeMap::new();
            for j in items {
                let Some(p) = j.get("pipeline").filter(|p| p.get("id").is_some()) else {
                    continue;
                };
                let id = p["id"].as_i64().unwrap_or_default();
                by_pipeline
                    .entry(id)
                    .or_insert_with(|| (p.clone(), Vec::new()))
                    .1
                    .push(j.clone());
            }
            for (id, (p, jobs)) in by_pipeline {
                data::upsert_pipeline(c, &p, false)?;
                data::replace_jobs(c, id, "build", &jobs)?;
            }
        }
        Res::Packages => data::replace_packages(c, items)?,
        Res::Deployments => {
            for x in items {
                data::upsert_deployment(c, x)?;
            }
        }
        Res::Environments => data::replace_environments(c, items)?,
        Res::Schedules => data::replace_schedules(c, items)?,
        Res::Variables => data::replace_variables(c, items, false)?,
        Res::Branches => data::replace_branches(c, items)?,
        Res::Tags => data::replace_tags(c, items)?,
        Res::Releases => data::replace_releases(c, items)?,
        Res::Labels => data::replace_labels(c, items)?,
        Res::Milestones => data::replace_milestones(c, items)?,
        Res::Members => data::replace_members(c, items)?,
        Res::Wiki => data::replace_wiki(c, items)?,
        Res::Comments => {}
        Res::Projects => {
            for x in items {
                store.index_upsert(x, "")?;
            }
        }
    }
    Ok(store)
}

/// A project workspace's own project, for `projects --remote` there.
pub fn load_self(raw: &Value) -> crate::store::Result<Store> {
    let store = Store::in_memory()?;
    store.set_project(raw)?;
    Ok(store)
}
