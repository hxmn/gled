//! The resource groups of a project pull (PLAN-0006).

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;

use serde_json::Value;
use tokio::task::JoinSet;

use super::{
    GroupReport, PullContext, Result, Step, SyncError, ago, day_before, due, later, minus_minutes,
};
use crate::api::Request;
use crate::api::endpoints::read as ep;
use crate::store::mirror::{self, Noteable};

const PER_ITEM_CONCURRENCY: usize = 16;

async fn fetch_all(cx: &PullContext, request: Request) -> Result<Vec<Value>> {
    Ok(cx.client.pager(request).all().await?)
}

async fn listing(cx: &PullContext, group: &str, request: Request) -> Result<Vec<Value>> {
    let mut pager = cx.client.pager(request);
    let mut out = Vec::new();
    cx.step(Step::Listed { group, items: 0 });
    while let Some(page) = pager.next_page().await? {
        out.extend(page);
        cx.step(Step::Listed {
            group,
            items: out.len(),
        });
    }
    Ok(out)
}

async fn fetch_optional(cx: &PullContext, request: Request) -> Result<Option<Vec<Value>>> {
    match cx.client.pager(request).all().await {
        Ok(v) => Ok(Some(v)),
        Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404)) => {
            tracing::debug!("unavailable: {e}");
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

async fn for_each_concurrent<T, F, Fut>(
    items: Vec<T>,
    f: F,
    tick: impl Fn(usize, usize),
) -> (usize, Option<String>)
where
    T: Send + 'static,
    F: Fn(T) -> Fut,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let total = items.len();
    let mut done = 0;
    tick(0, total);
    let mut set = JoinSet::new();
    let mut failures = 0;
    let mut first = None;
    let mut record = |r: std::result::Result<Result<()>, tokio::task::JoinError>| {
        done += 1;
        tick(done, total);
        let err = match r {
            Ok(Ok(())) => return,
            Ok(Err(e)) => e.to_string(),
            Err(e) => e.to_string(),
        };
        failures += 1;
        first.get_or_insert(err);
    };
    for item in items {
        while set.len() >= PER_ITEM_CONCURRENCY {
            if let Some(r) = set.join_next().await {
                record(r);
            }
        }
        set.spawn(f(item));
    }
    while let Some(r) = set.join_next().await {
        record(r);
    }
    (failures, first)
}

fn max_updated(items: &[Value]) -> Option<String> {
    items
        .iter()
        .filter_map(|v| v.get("updated_at").and_then(Value::as_str))
        .map(str::to_string)
        .fold(None, |acc, t| later(acc, Some(t)))
}

fn users_of(items: &[Value]) -> Vec<Value> {
    let mut users = Vec::new();
    for v in items {
        mirror::collect_users(v, &mut users);
    }
    users
}

/// iids that got comment events since the last sync (ADR-0015).
#[derive(Default, Clone)]
pub(crate) struct CommentTargets {
    mrs: BTreeSet<i64>,
    issues: BTreeSet<i64>,
    warning: Option<String>,
}

async fn comment_targets(cx: &PullContext) -> CommentTargets {
    let db = cx.db.clone();
    let wm = db
        .run(|s| {
            // The earlier watermark covers the events of both groups (ADR-0015).
            Ok(super::earlier(
                s.watermark("merge_requests")?,
                s.watermark("issues")?,
            ))
        })
        .await
        .ok()
        .flatten();
    let Some(after) = wm.as_deref().and_then(day_before) else {
        return CommentTargets::default();
    };
    match fetch_optional(cx, ep::comment_events(cx.project_id, &after)).await {
        Ok(Some(events)) => {
            let mut t = CommentTargets::default();
            for e in events {
                let iid = e.pointer("/note/noteable_iid").and_then(Value::as_i64);
                match (
                    e.pointer("/note/noteable_type").and_then(Value::as_str),
                    iid,
                ) {
                    (Some("MergeRequest"), Some(iid)) => {
                        t.mrs.insert(iid);
                    }
                    (Some("Issue"), Some(iid)) => {
                        t.issues.insert(iid);
                    }
                    _ => {}
                }
            }
            t
        }
        Ok(None) => CommentTargets {
            warning: Some(
                "project events unavailable; comments on closed items may be missed".into(),
            ),
            ..Default::default()
        },
        Err(e) => CommentTargets {
            warning: Some(format!(
                "cannot read project events ({e}); comments on closed items may be missed"
            )),
            ..Default::default()
        },
    }
}

pub(crate) async fn run_all(cx: Arc<PullContext>) -> Vec<GroupReport> {
    let targets = if cx.options.wants("mrs") || cx.options.wants("issues") {
        comment_targets(&cx).await
    } else {
        CommentTargets::default()
    };
    let mut set: JoinSet<GroupReport> = JoinSet::new();
    for &name in super::GROUPS {
        if !cx.options.wants(name) {
            continue;
        }
        let c = cx.clone();
        let t = targets.clone();
        set.spawn(async move {
            c.step(Step::Start(name));
            let res = match name {
                "project" => project(&c).await,
                "members" => members(&c).await,
                "labels" => {
                    replace_simple(
                        &c,
                        "labels",
                        ep::labels(c.project_id),
                        mirror::replace_labels,
                    )
                    .await
                }
                "milestones" => {
                    replace_simple(
                        &c,
                        "milestones",
                        ep::milestones(c.project_id),
                        mirror::replace_milestones,
                    )
                    .await
                }
                "repo" => repo(&c).await,
                "wiki" => wiki(&c).await,
                "mrs" => noteables(&c, Noteable::MergeRequest, &t).await,
                "issues" => noteables(&c, Noteable::Issue, &t).await,
                "ci" => ci(&c).await,
                "deployments" => deployments(&c).await,
                "environments" => {
                    replace_simple(
                        &c,
                        "environments",
                        ep::environments(c.project_id),
                        mirror::replace_environments,
                    )
                    .await
                }
                "schedules" => {
                    replace_simple(
                        &c,
                        "schedules",
                        ep::schedules(c.project_id),
                        mirror::replace_schedules,
                    )
                    .await
                }
                "variables" => variables(&c).await,
                "packages" => packages(&c).await,
                _ => Err(SyncError::Other(format!("unknown group {name}"))),
            };
            c.step(Step::Done(name));
            res.unwrap_or_else(|e| GroupReport::failed(name, &e))
        });
    }
    let mut reports = Vec::new();
    while let Some(r) = set.join_next().await {
        match r {
            Ok(rep) => reports.push(rep),
            Err(e) => reports.push(GroupReport::failed("internal", &SyncError::from(e))),
        }
    }
    if cx.options.artifacts || cx.options.packages {
        cx.step(Step::Start("blobs"));
        reports.push(
            super::root::blobs(&cx)
                .await
                .unwrap_or_else(|e| GroupReport::failed("blobs", &e)),
        );
        cx.step(Step::Done("blobs"));
    }
    let order = |g: &str| {
        super::GROUPS
            .iter()
            .position(|x| *x == g)
            .unwrap_or(usize::MAX)
    };
    reports.sort_by_key(|r| order(r.group));
    reports
}

async fn project(cx: &PullContext) -> Result<GroupReport> {
    let raw = cx
        .client
        .send(&Request::get(format!("projects/{}", cx.project_id)))
        .await?
        .body;
    cx.db
        .run(move |s| {
            s.set_project(&raw)?;
            s.set_synced("project", None, false)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("project", 1))
}

async fn members(cx: &PullContext) -> Result<GroupReport> {
    let all = fetch_all(cx, ep::members_all(cx.project_id)).await?;
    let n = all.len();
    cx.db
        .transact(move |c| {
            mirror::replace_members(c, &all)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("members", n))
}

async fn replace_simple(
    cx: &PullContext,
    group: &'static str,
    request: Request,
    write: fn(&rusqlite::Connection, &[Value]) -> crate::store::Result<()>,
) -> Result<GroupReport> {
    let all = fetch_all(cx, request).await?;
    let n = all.len();
    cx.db
        .transact(move |c| {
            mirror::upsert_users(c, &users_of(&all))?;
            write(c, &all)?;
            Ok(())
        })
        .await?;
    cx.db
        .run(move |s| Ok(s.set_synced(group, None, false)?))
        .await?;
    Ok(GroupReport::ok(group, n))
}

async fn repo(cx: &PullContext) -> Result<GroupReport> {
    let (branches, tags, pb, pt, releases) = tokio::join!(
        fetch_all(cx, ep::branches(cx.project_id)),
        fetch_all(cx, ep::tags(cx.project_id)),
        fetch_optional(cx, ep::protected_branches(cx.project_id)),
        fetch_optional(cx, ep::protected_tags(cx.project_id)),
        fetch_optional(cx, ep::releases(cx.project_id)),
    );
    let (branches, tags) = (branches?, tags?);
    let (pb, pt, releases) = (
        pb?.unwrap_or_default(),
        pt?.unwrap_or_default(),
        releases?.unwrap_or_default(),
    );
    let detail = format!(
        "{} branches, {} tags, {} protected, {} releases",
        branches.len(),
        tags.len(),
        pb.len() + pt.len(),
        releases.len()
    );
    let n = branches.len() + tags.len() + releases.len();
    cx.db
        .transact(move |c| {
            mirror::replace_branches(c, &branches)?;
            mirror::replace_tags(c, &tags)?;
            mirror::replace_protected(c, "branch", &pb)?;
            mirror::replace_protected(c, "tag", &pt)?;
            mirror::upsert_users(c, &users_of(&releases))?;
            mirror::replace_releases(c, &releases)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("repo", n).detail(detail))
}

async fn wiki(cx: &PullContext) -> Result<GroupReport> {
    let Some(pages) = fetch_optional(cx, ep::wikis(cx.project_id)).await? else {
        return Ok(GroupReport::skipped(
            "wiki",
            "wiki disabled or not accessible",
        ));
    };
    let n = pages.len();
    cx.db
        .transact(move |c| {
            mirror::replace_wiki(c, &pages)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("wiki", n))
}

async fn noteables(
    cx: &PullContext,
    kind: Noteable,
    targets: &CommentTargets,
) -> Result<GroupReport> {
    let (group, resource, table) = match kind {
        Noteable::MergeRequest => ("mrs", "merge_requests", "merge_requests"),
        Noteable::Issue => ("issues", "issues", "issues"),
    };
    let (wm, last_reconcile) = cx
        .db
        .run(move |s| Ok((s.watermark(resource)?, s.last_reconcile(resource)?)))
        .await?;
    let reconcile = cx.options.full
        || wm.is_none()
        || due(last_reconcile.as_deref(), cx.options.reconcile_every);
    let since = if reconcile {
        None
    } else {
        wm.as_deref().and_then(|w| minus_minutes(w, 5))
    };
    let req = match kind {
        Noteable::MergeRequest => ep::merge_requests(cx.project_id, "all", since.as_deref()),
        Noteable::Issue => ep::issues(cx.project_id, "all", since.as_deref()),
    };
    let listed = listing(cx, group, req).await?;
    let new_wm = later(wm.clone(), max_updated(&listed));
    let n_listed = listed.len();

    // Chunks keep a huge first sync out of one giant transaction (ADR-0021).
    let mut changed: BTreeSet<(i64, i64)> = BTreeSet::new();
    let mut listed_iids = Vec::with_capacity(listed.len());
    for chunk in listed.chunks(200) {
        let chunk = chunk.to_vec();
        let ups = cx
            .db
            .transact(move |c| {
                mirror::upsert_users(c, &users_of(&chunk))?;
                let mut out = Vec::new();
                for x in &chunk {
                    out.push(match kind {
                        Noteable::MergeRequest => mirror::upsert_mr(c, x)?,
                        Noteable::Issue => mirror::upsert_issue(c, x)?,
                    });
                }
                Ok(out)
            })
            .await?;
        for u in ups {
            listed_iids.push(u.iid);
            if u.changed || reconcile {
                changed.insert((u.id, u.iid));
            }
        }
    }

    let mut deleted = 0;
    if since.is_none() {
        let present = listed_iids.clone();
        deleted = cx
            .db
            .run(move |s| {
                Ok(mirror::mark_missing_deleted(
                    s.connection(),
                    table,
                    &present,
                )?)
            })
            .await?;
    }

    // Changed, open and commented items need their discussions refreshed (ADR-0015).
    let all = cx.db.run(move |s| Ok(s.all_iids(kind)?)).await?;
    let open: BTreeSet<i64> = cx
        .db
        .run(move |s| Ok(s.open_iids(kind)?))
        .await?
        .into_iter()
        .collect();
    let commented = match kind {
        Noteable::MergeRequest => &targets.mrs,
        Noteable::Issue => &targets.issues,
    };
    let mut work: Vec<(i64, i64)> = all
        .into_iter()
        .filter(|(id, iid)| {
            changed.contains(&(*id, *iid)) || open.contains(iid) || commented.contains(iid)
        })
        .collect();
    work.sort();
    let n_work = work.len();

    let pid = cx.project_id;
    let client = cx.client.clone();
    let db = cx.db.clone();
    let approvals = cx.options.fetch_approvals && kind == Noteable::MergeRequest;
    let events = cx.options.resource_events;
    let tick = |done, total| cx.step(Step::Advance { group, done, total });
    let (failures, first_err) = for_each_concurrent(
        work,
        move |(id, iid)| {
            let client = client.clone();
            let db = db.clone();
            async move {
                let req = match kind {
                    Noteable::MergeRequest => ep::mr_discussions(pid, iid),
                    Noteable::Issue => ep::issue_discussions(pid, iid),
                };
                let discussions = client.pager(req).all().await?;
                let approval = if approvals {
                    match client.send(&ep::mr_approvals(pid, iid)).await {
                        Ok(r) => Some(r.body),
                        Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404)) => None,
                        Err(e) => return Err(e.into()),
                    }
                } else {
                    None
                };
                let mut res_events = Vec::new();
                if events {
                    let noteable = match kind {
                        Noteable::MergeRequest => "merge_requests",
                        Noteable::Issue => "issues",
                    };
                    for k in ["label", "state", "milestone"] {
                        let evs = client
                            .pager(ep::resource_events(pid, noteable, iid, k))
                            .all()
                            .await?;
                        res_events.push((k, evs));
                    }
                }
                db.transact(move |c| {
                    mirror::upsert_users(c, &users_of(&discussions))?;
                    mirror::replace_discussions(c, kind, iid, &discussions)?;
                    if let Some(a) = approval {
                        mirror::upsert_users(c, &users_of(std::slice::from_ref(&a)))?;
                        mirror::upsert_approvals(c, id, &a)?;
                    }
                    for (k, evs) in res_events {
                        mirror::upsert_resource_events(c, k, kind, iid, &evs)?;
                    }
                    Ok(())
                })
                .await
            }
        },
        tick,
    )
    .await;

    if failures > 0 {
        return Err(SyncError::Other(format!(
            "{failures} of {n_work} discussion refreshes failed (first: {})",
            first_err.unwrap_or_default()
        )));
    }
    let wm_store = new_wm.clone();
    cx.db
        .run(move |s| Ok(s.set_synced(resource, wm_store.as_deref(), reconcile)?))
        .await?;
    let mut detail = format!(
        "{} listed{}, {} with discussions refreshed",
        n_listed,
        if since.is_some() {
            " (incremental)"
        } else {
            ""
        },
        n_work
    );
    if deleted > 0 {
        detail.push_str(&format!(", {deleted} deleted on the server"));
    }
    if let Some(w) = &targets.warning {
        detail.push_str(&format!("; {w}"));
    }
    Ok(GroupReport::ok(group, n_listed).detail(detail))
}

async fn ci(cx: &PullContext) -> Result<GroupReport> {
    let wm = cx.db.run(|s| Ok(s.watermark("pipelines")?)).await?;
    let window = cx.options.ci_since.and_then(ago);
    let since = if cx.options.full {
        window.clone()
    } else {
        later(
            wm.as_deref().and_then(|w| minus_minutes(w, 5)),
            window.clone(),
        )
    };
    let (main, child) = tokio::join!(
        listing(
            cx,
            "ci",
            ep::pipelines(cx.project_id, since.as_deref(), false)
        ),
        fetch_optional(cx, ep::pipelines(cx.project_id, since.as_deref(), true)),
    );
    let main = main?;
    let child = child?.unwrap_or_default();
    let new_wm = later(wm, later(max_updated(&main), max_updated(&child)));
    let mut seen = BTreeSet::new();
    let mut work = Vec::new();
    for (p, is_child) in main
        .into_iter()
        .map(|p| (p, false))
        .chain(child.into_iter().map(|p| (p, true)))
    {
        if let Some(id) = p.get("id").and_then(Value::as_i64)
            && seen.insert(id)
        {
            work.push((id, p, is_child));
        }
    }
    let n = work.len();
    let pid = cx.project_id;
    let client = cx.client.clone();
    let db = cx.db.clone();
    let trigger_jobs = cx.options.version.at_least(19, 2);
    let tick = |done, total| {
        cx.step(Step::Advance {
            group: "ci",
            done,
            total,
        })
    };
    let (failures, first_err) = for_each_concurrent(
        work,
        move |(id, listed, is_child)| {
            let client = client.clone();
            let db = db.clone();
            async move {
                let detail_req = ep::pipeline(pid, id);
                let (detail, jobs, bridges) = tokio::join!(
                    client.send(&detail_req),
                    client.pager(ep::pipeline_jobs(pid, id)).all(),
                    client
                        .pager(ep::pipeline_trigger_jobs(pid, id, trigger_jobs))
                        .all(),
                );
                let detail = detail.map(|r| r.body).unwrap_or(listed);
                let jobs = jobs?;
                let bridges = match bridges {
                    Ok(b) => b,
                    Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(404)) => Vec::new(),
                    Err(e) => return Err(e.into()),
                };
                db.transact(move |c| {
                    let mut all = vec![detail.clone()];
                    all.extend(jobs.iter().cloned());
                    mirror::upsert_users(c, &users_of(&all))?;
                    mirror::upsert_pipeline(c, &detail, is_child)?;
                    mirror::replace_jobs(c, id, "build", &jobs)?;
                    mirror::replace_jobs(c, id, "bridge", &bridges)?;
                    Ok(())
                })
                .await
            }
        },
        tick,
    )
    .await;
    if failures > 0 {
        return Err(SyncError::Other(format!(
            "{failures} of {n} pipelines failed (first: {})",
            first_err.unwrap_or_default()
        )));
    }
    cx.db
        .run(move |s| Ok(s.set_synced("pipelines", new_wm.as_deref(), false)?))
        .await?;
    let window_note = match window {
        Some(w) => format!("since {}", &w[..10]),
        None => "all history".into(),
    };
    Ok(GroupReport::ok("ci", n).detail(format!("{n} pipelines updated ({window_note})")))
}

async fn deployments(cx: &PullContext) -> Result<GroupReport> {
    let wm = cx.db.run(|s| Ok(s.watermark("deployments")?)).await?;
    let window = cx.options.ci_since.and_then(ago);
    let since = if cx.options.full {
        window
    } else {
        later(wm.as_deref().and_then(|w| minus_minutes(w, 5)), window)
    };
    let Some(list) = fetch_optional(cx, ep::deployments(cx.project_id, since.as_deref())).await?
    else {
        return Ok(GroupReport::skipped("deployments", "not accessible"));
    };
    let n = list.len();
    let new_wm = later(wm, max_updated(&list));
    cx.db
        .transact(move |c| {
            mirror::upsert_users(c, &users_of(&list))?;
            for d in &list {
                mirror::upsert_deployment(c, d)?;
            }
            Ok(())
        })
        .await?;
    cx.db
        .run(move |s| Ok(s.set_synced("deployments", new_wm.as_deref(), false)?))
        .await?;
    Ok(GroupReport::ok("deployments", n))
}

async fn variables(cx: &PullContext) -> Result<GroupReport> {
    let Some(vars) = fetch_optional(cx, ep::variables(cx.project_id)).await? else {
        return Ok(GroupReport::skipped(
            "variables",
            "needs the Maintainer role",
        ));
    };
    let n = vars.len();
    let keep = cx.options.keep_variable_values;
    cx.db
        .transact(move |c| {
            mirror::replace_variables(c, &vars, keep)?;
            Ok(())
        })
        .await?;
    let r = GroupReport::ok("variables", n);
    Ok(if keep {
        r.detail("values stored (fetch.ci_variable_values=true)")
    } else {
        r.detail("keys and flags only")
    })
}

async fn packages(cx: &PullContext) -> Result<GroupReport> {
    let Some(mut pkgs) = fetch_optional(cx, ep::packages(cx.project_id)).await? else {
        return Ok(GroupReport::skipped(
            "packages",
            "package registry disabled or not accessible",
        ));
    };
    let pid = cx.project_id;
    let mut files = JoinSet::new();
    for (idx, p) in pkgs.iter().enumerate() {
        if let Some(id) = p.get("id").and_then(Value::as_i64) {
            let client = cx.client.clone();
            files.spawn(async move { (idx, client.pager(ep::package_files(pid, id)).all().await) });
        }
    }
    let total = files.len();
    let mut done = 0;
    while let Some(r) = files.join_next().await {
        done += 1;
        cx.step(Step::Advance {
            group: "packages",
            done,
            total,
        });
        let (idx, res) = r?;
        let f = res?;
        if let Some(o) = pkgs[idx].as_object_mut() {
            o.insert("_files".into(), Value::Array(f));
        }
    }
    let n = pkgs.len();
    cx.db
        .transact(move |c| {
            mirror::upsert_users(c, &users_of(&pkgs))?;
            mirror::replace_packages(c, &pkgs)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("packages", n))
}
