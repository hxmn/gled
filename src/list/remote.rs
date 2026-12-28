//! `gled list --remote`: fetch a resource live and load it into an in-memory DB with the same
//! `data::*` functions `pull` uses, so the listing SQL and columns are identical (ADR-0017).

use std::collections::BTreeMap;

use serde_json::Value;
use tokio::task::JoinSet;

use super::Resource;
use crate::api::endpoints::read as ep;
use crate::api::endpoints::{groups, projects};
use crate::api::{Client, Request};
use crate::store::{Store, mirror};

/// Server-side narrowing and the fetch cap.
#[derive(Debug, Clone)]
pub struct FetchOptions {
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

async fn capped(client: &Client, request: Request, max: usize) -> Result<Fetched, String> {
    let mut pager = client.pager(request);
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

fn plain(pattern: &Option<String>) -> Option<&str> {
    pattern.as_deref().filter(|s| !s.contains(['*', '?', '[']))
}

/// The objects of `resource` in project `project_id`. `projects` takes the root's group id (or `None` for
/// an instance root, or the project itself when `project` is set).
pub async fn fetch(
    client: &Client,
    project_id: u64,
    resource: Resource,
    options: &FetchOptions,
) -> Result<Fetched, String> {
    let single_status = (options.status.len() == 1).then(|| options.status[0].as_str());
    let req = match resource {
        Resource::Mrs => {
            let state = options
                .state
                .as_deref()
                .filter(|s| !s.contains(','))
                .unwrap_or("all");
            ep::merge_requests(project_id, state, None).query("sort", "desc")
        }
        Resource::Issues => {
            let state = options
                .state
                .as_deref()
                .filter(|s| !s.contains(','))
                .unwrap_or("all");
            ep::issues(project_id, state, None).query("sort", "desc")
        }
        Resource::Pipelines => {
            let mut r = ep::pipelines(project_id, None, false)
                .query("order_by", "id")
                .query("sort", "desc");
            if let Some(g) = plain(&options.git_ref) {
                r = r.query("ref", g);
            }
            if let Some(s) = single_status {
                r = r.query("status", s);
            }
            r
        }
        Resource::Jobs | Resource::Artifacts => {
            let mut r = ep::project_jobs(project_id);
            if let (Resource::Jobs, Some(s)) = (resource, single_status) {
                r = r.query("scope[]", s);
            }
            r
        }
        Resource::Packages => ep::packages(project_id).query("sort", "desc"),
        Resource::Deployments => ep::deployments(project_id, None)
            .query("order_by", "id")
            .query("sort", "desc"),
        Resource::Environments => ep::environments(project_id),
        Resource::Schedules => ep::schedules(project_id),
        Resource::Variables => ep::variables(project_id),
        Resource::Branches => ep::branches(project_id),
        Resource::Tags => ep::tags(project_id),
        Resource::Releases => ep::releases(project_id),
        Resource::Labels => ep::labels(project_id),
        Resource::Milestones => ep::milestones(project_id),
        Resource::Members => ep::members_all(project_id),
        Resource::Wiki => ep::wikis(project_id),
        Resource::Comments => {
            return Err(
                "comments are only listed from the local database (fetching them takes one request per MR or issue); run `gled pull` and drop --remote".into(),
            );
        }
        Resource::Projects => Request::get(format!("projects/{project_id}")),
    };
    if resource == Resource::Projects {
        let one = client.send(&req).await.map_err(|e| e.to_string())?.body;
        return Ok(Fetched {
            items: vec![one],
            truncated: false,
        });
    }
    let mut got = capped(client, req, options.max).await?;
    if resource == Resource::Packages {
        package_files(client, project_id, &mut got.items).await?;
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

async fn package_files(
    client: &Client,
    project_id: u64,
    packages: &mut [Value],
) -> Result<(), String> {
    let mut set = JoinSet::new();
    for (idx, p) in packages.iter().enumerate() {
        if let Some(id) = p.get("id").and_then(Value::as_i64) {
            let client = client.clone();
            set.spawn(async move {
                (
                    idx,
                    client.pager(ep::package_files(project_id, id)).all().await,
                )
            });
        }
    }
    while let Some(r) = set.join_next().await {
        let (idx, files) = r.map_err(|e| e.to_string())?;
        let files = files.map_err(|e| e.to_string())?;
        if let Some(o) = packages[idx].as_object_mut() {
            o.insert("_files".into(), Value::Array(files));
        }
    }
    Ok(())
}

/// Load fetched objects into a fresh in-memory DB.
pub fn load(resource: Resource, items: &[Value]) -> crate::store::Result<Store> {
    let store = Store::in_memory()?;
    let c = store.connection();
    let mut users = Vec::new();
    for v in items {
        mirror::collect_users(v, &mut users);
    }
    mirror::upsert_users(c, &users)?;
    match resource {
        Resource::Mrs => {
            for x in items {
                mirror::upsert_mr(c, x)?;
            }
        }
        Resource::Issues => {
            for x in items {
                mirror::upsert_issue(c, x)?;
            }
        }
        Resource::Pipelines => {
            for x in items {
                mirror::upsert_pipeline(c, x, false)?;
            }
        }
        Resource::Jobs | Resource::Artifacts => {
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
                mirror::upsert_pipeline(c, &p, false)?;
                mirror::replace_jobs(c, id, "build", &jobs)?;
            }
        }
        Resource::Packages => mirror::replace_packages(c, items)?,
        Resource::Deployments => {
            for x in items {
                mirror::upsert_deployment(c, x)?;
            }
        }
        Resource::Environments => mirror::replace_environments(c, items)?,
        Resource::Schedules => mirror::replace_schedules(c, items)?,
        Resource::Variables => mirror::replace_variables(c, items, false)?,
        Resource::Branches => mirror::replace_branches(c, items)?,
        Resource::Tags => mirror::replace_tags(c, items)?,
        Resource::Releases => mirror::replace_releases(c, items)?,
        Resource::Labels => mirror::replace_labels(c, items)?,
        Resource::Milestones => mirror::replace_milestones(c, items)?,
        Resource::Members => mirror::replace_members(c, items)?,
        Resource::Wiki => mirror::replace_wiki(c, items)?,
        Resource::Comments => {}
        Resource::Projects => {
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
