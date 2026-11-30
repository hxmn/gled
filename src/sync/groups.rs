//! The resource groups of a project pull (plan 0006).

use std::collections::BTreeSet;
use std::future::Future;
use std::sync::Arc;

use serde_json::Value;
use tokio::task::JoinSet;

use super::{
    Ctx, GroupReport, Result, Step, SyncError, ago, day_before, due, later, minus_minutes,
};
use crate::api::Request;
use crate::api::endpoints::data as ep;
use crate::store::data::{self, Noteable};

/// Discussion refreshes (or other per-item work) in flight per group.
const PER_ITEM_CONCURRENCY: usize = 16;

async fn fetch_all(ctx: &Ctx, req: Request) -> Result<Vec<Value>> {
    Ok(ctx.client.pager(req).all().await?)
}

/// Like [`fetch_all`], reporting the running item count of `group` after every page.
async fn listing(ctx: &Ctx, group: &str, req: Request) -> Result<Vec<Value>> {
    let mut pager = ctx.client.pager(req);
    let mut out = Vec::new();
    ctx.step(Step::Listed { group, items: 0 });
    while let Some(page) = pager.next_page().await? {
        out.extend(page);
        ctx.step(Step::Listed {
            group,
            items: out.len(),
        });
    }
    Ok(out)
}

/// Like [`fetch_all`], but `None` when the feature is unavailable (403/404).
async fn fetch_optional(ctx: &Ctx, req: Request) -> Result<Option<Vec<Value>>> {
    match ctx.client.pager(req).all().await {
        Ok(v) => Ok(Some(v)),
        Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404)) => {
            tracing::debug!("unavailable: {e}");
            Ok(None)
        }
        Err(e) => Err(e.into()),
    }
}

/// Run `f` for every item with bounded concurrency, calling `tick(done, total)` as items finish;
/// returns the number of failures and the first error message.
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
        data::collect_users(v, &mut users);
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

async fn comment_targets(ctx: &Ctx) -> CommentTargets {
    let db = ctx.db.clone();
    let wm = db
        .run(|s| {
            // The earlier of the two, so both groups see all relevant events.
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
    match fetch_optional(ctx, ep::comment_events(ctx.pid, &after)).await {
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

pub(crate) async fn run_all(ctx: Arc<Ctx>) -> Vec<GroupReport> {
    let targets = if ctx.opts.wants("mrs") || ctx.opts.wants("issues") {
        comment_targets(&ctx).await
    } else {
        CommentTargets::default()
    };
    let mut set: JoinSet<GroupReport> = JoinSet::new();
    for &name in super::GROUPS {
        if !ctx.opts.wants(name) {
            continue;
        }
        let c = ctx.clone();
        let t = targets.clone();
        set.spawn(async move {
            c.step(Step::Start(name));
            let res = match name {
                "project" => project(&c).await,
                "members" => members(&c).await,
                "labels" => {
                    replace_simple(&c, "labels", ep::labels(c.pid), data::replace_labels).await
                }
                "milestones" => {
                    replace_simple(
                        &c,
                        "milestones",
                        ep::milestones(c.pid),
                        data::replace_milestones,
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
                        ep::environments(c.pid),
                        data::replace_environments,
                    )
                    .await
                }
                "schedules" => {
                    replace_simple(
                        &c,
                        "schedules",
                        ep::schedules(c.pid),
                        data::replace_schedules,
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
    if ctx.opts.artifacts || ctx.opts.packages {
        ctx.step(Step::Start("blobs"));
        reports.push(
            super::root::blobs(&ctx)
                .await
                .unwrap_or_else(|e| GroupReport::failed("blobs", &e)),
        );
        ctx.step(Step::Done("blobs"));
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

async fn project(ctx: &Ctx) -> Result<GroupReport> {
    let raw = ctx
        .client
        .send(&Request::get(format!("projects/{}", ctx.pid)))
        .await?
        .body;
    ctx.db
        .run(move |s| {
            s.set_project(&raw)?;
            s.set_synced("project", None, false)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("project", 1))
}

async fn members(ctx: &Ctx) -> Result<GroupReport> {
    let all = fetch_all(ctx, ep::members_all(ctx.pid)).await?;
    let n = all.len();
    ctx.db
        .tx(move |c| {
            data::replace_members(c, &all)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("members", n))
}

async fn replace_simple(
    ctx: &Ctx,
    group: &'static str,
    req: Request,
    write: fn(&rusqlite::Connection, &[Value]) -> crate::store::Result<()>,
) -> Result<GroupReport> {
    let all = fetch_all(ctx, req).await?;
    let n = all.len();
    ctx.db
        .tx(move |c| {
            data::upsert_users(c, &users_of(&all))?;
            write(c, &all)?;
            Ok(())
        })
        .await?;
    ctx.db
        .run(move |s| Ok(s.set_synced(group, None, false)?))
        .await?;
    Ok(GroupReport::ok(group, n))
}

async fn repo(ctx: &Ctx) -> Result<GroupReport> {
    let (branches, tags, pb, pt, releases) = tokio::join!(
        fetch_all(ctx, ep::branches(ctx.pid)),
        fetch_all(ctx, ep::tags(ctx.pid)),
        fetch_optional(ctx, ep::protected_branches(ctx.pid)),
        fetch_optional(ctx, ep::protected_tags(ctx.pid)),
        fetch_optional(ctx, ep::releases(ctx.pid)),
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
    ctx.db
        .tx(move |c| {
            data::replace_branches(c, &branches)?;
            data::replace_tags(c, &tags)?;
            data::replace_protected(c, "branch", &pb)?;
            data::replace_protected(c, "tag", &pt)?;
            data::upsert_users(c, &users_of(&releases))?;
            data::replace_releases(c, &releases)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("repo", n).detail(detail))
}

async fn wiki(ctx: &Ctx) -> Result<GroupReport> {
    let Some(pages) = fetch_optional(ctx, ep::wikis(ctx.pid)).await? else {
        return Ok(GroupReport::skipped(
            "wiki",
            "wiki disabled or not accessible",
        ));
    };
    let n = pages.len();
    ctx.db
        .tx(move |c| {
            data::replace_wiki(c, &pages)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("wiki", n))
}

/// MRs or issues: incremental listing, then discussions (+ approvals, events) of affected items.
async fn noteables(ctx: &Ctx, kind: Noteable, targets: &CommentTargets) -> Result<GroupReport> {
    let (group, resource, table) = match kind {
        Noteable::MergeRequest => ("mrs", "merge_requests", "merge_requests"),
        Noteable::Issue => ("issues", "issues", "issues"),
    };
    let (wm, last_reconcile) = ctx
        .db
        .run(move |s| Ok((s.watermark(resource)?, s.last_reconcile(resource)?)))
        .await?;
    let reconcile =
        ctx.opts.full || wm.is_none() || due(last_reconcile.as_deref(), ctx.opts.reconcile_every);
    let since = if reconcile {
        None
    } else {
        wm.as_deref().and_then(|w| minus_minutes(w, 5))
    };
    let req = match kind {
        Noteable::MergeRequest => ep::merge_requests(ctx.pid, "all", since.as_deref()),
        Noteable::Issue => ep::issues(ctx.pid, "all", since.as_deref()),
    };
    let listed = listing(ctx, group, req).await?;
    let new_wm = later(wm.clone(), max_updated(&listed));
    let n_listed = listed.len();

    // Upsert in chunks so a huge first sync does not hold one giant transaction.
    let mut changed: BTreeSet<(i64, i64)> = BTreeSet::new();
    let mut listed_iids = Vec::with_capacity(listed.len());
    for chunk in listed.chunks(200) {
        let chunk = chunk.to_vec();
        let ups = ctx
            .db
            .tx(move |c| {
                data::upsert_users(c, &users_of(&chunk))?;
                let mut out = Vec::new();
                for x in &chunk {
                    out.push(match kind {
                        Noteable::MergeRequest => data::upsert_mr(c, x)?,
                        Noteable::Issue => data::upsert_issue(c, x)?,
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
        // The listing was complete: anything else is gone.
        let present = listed_iids.clone();
        deleted = ctx
            .db
            .run(move |s| Ok(data::mark_missing_deleted(s.conn(), table, &present)?))
            .await?;
    }

    // Targets: changed + open + commented (ADR-0015).
    let all = ctx.db.run(move |s| Ok(s.all_iids(kind)?)).await?;
    let open: BTreeSet<i64> = ctx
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

    let pid = ctx.pid;
    let client = ctx.client.clone();
    let db = ctx.db.clone();
    let approvals = ctx.opts.fetch_approvals && kind == Noteable::MergeRequest;
    let events = ctx.opts.resource_events;
    let tick = |done, total| ctx.step(Step::Advance { group, done, total });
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
                db.tx(move |c| {
                    data::upsert_users(c, &users_of(&discussions))?;
                    data::replace_discussions(c, kind, iid, &discussions)?;
                    if let Some(a) = approval {
                        data::upsert_users(c, &users_of(std::slice::from_ref(&a)))?;
                        data::upsert_approvals(c, id, &a)?;
                    }
                    for (k, evs) in res_events {
                        data::upsert_resource_events(c, k, kind, iid, &evs)?;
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
    ctx.db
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

async fn ci(ctx: &Ctx) -> Result<GroupReport> {
    let wm = ctx.db.run(|s| Ok(s.watermark("pipelines")?)).await?;
    let window = ctx.opts.ci_since.and_then(ago);
    let since = if ctx.opts.full {
        window.clone()
    } else {
        later(
            wm.as_deref().and_then(|w| minus_minutes(w, 5)),
            window.clone(),
        )
    };
    let (main, child) = tokio::join!(
        listing(ctx, "ci", ep::pipelines(ctx.pid, since.as_deref(), false)),
        fetch_optional(ctx, ep::pipelines(ctx.pid, since.as_deref(), true)),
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
    let pid = ctx.pid;
    let client = ctx.client.clone();
    let db = ctx.db.clone();
    let trigger_jobs = ctx.opts.version.at_least(19, 2);
    let tick = |done, total| {
        ctx.step(Step::Advance {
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
                db.tx(move |c| {
                    let mut all = vec![detail.clone()];
                    all.extend(jobs.iter().cloned());
                    data::upsert_users(c, &users_of(&all))?;
                    data::upsert_pipeline(c, &detail, is_child)?;
                    data::replace_jobs(c, id, "build", &jobs)?;
                    data::replace_jobs(c, id, "bridge", &bridges)?;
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
    ctx.db
        .run(move |s| Ok(s.set_synced("pipelines", new_wm.as_deref(), false)?))
        .await?;
    let window_note = match window {
        Some(w) => format!("since {}", &w[..10]),
        None => "all history".into(),
    };
    Ok(GroupReport::ok("ci", n).detail(format!("{n} pipelines updated ({window_note})")))
}

async fn deployments(ctx: &Ctx) -> Result<GroupReport> {
    let wm = ctx.db.run(|s| Ok(s.watermark("deployments")?)).await?;
    let window = ctx.opts.ci_since.and_then(ago);
    let since = if ctx.opts.full {
        window
    } else {
        later(wm.as_deref().and_then(|w| minus_minutes(w, 5)), window)
    };
    let Some(list) = fetch_optional(ctx, ep::deployments(ctx.pid, since.as_deref())).await? else {
        return Ok(GroupReport::skipped("deployments", "not accessible"));
    };
    let n = list.len();
    let new_wm = later(wm, max_updated(&list));
    ctx.db
        .tx(move |c| {
            data::upsert_users(c, &users_of(&list))?;
            for d in &list {
                data::upsert_deployment(c, d)?;
            }
            Ok(())
        })
        .await?;
    ctx.db
        .run(move |s| Ok(s.set_synced("deployments", new_wm.as_deref(), false)?))
        .await?;
    Ok(GroupReport::ok("deployments", n))
}

async fn variables(ctx: &Ctx) -> Result<GroupReport> {
    let Some(vars) = fetch_optional(ctx, ep::variables(ctx.pid)).await? else {
        return Ok(GroupReport::skipped(
            "variables",
            "needs the Maintainer role",
        ));
    };
    let n = vars.len();
    let keep = ctx.opts.keep_variable_values;
    ctx.db
        .tx(move |c| {
            data::replace_variables(c, &vars, keep)?;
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

async fn packages(ctx: &Ctx) -> Result<GroupReport> {
    let Some(mut pkgs) = fetch_optional(ctx, ep::packages(ctx.pid)).await? else {
        return Ok(GroupReport::skipped(
            "packages",
            "package registry disabled or not accessible",
        ));
    };
    let pid = ctx.pid;
    let mut files = JoinSet::new();
    for (idx, p) in pkgs.iter().enumerate() {
        if let Some(id) = p.get("id").and_then(Value::as_i64) {
            let client = ctx.client.clone();
            files.spawn(async move { (idx, client.pager(ep::package_files(pid, id)).all().await) });
        }
    }
    let total = files.len();
    let mut done = 0;
    while let Some(r) = files.join_next().await {
        done += 1;
        ctx.step(Step::Advance {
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
    ctx.db
        .tx(move |c| {
            data::upsert_users(c, &users_of(&pkgs))?;
            data::replace_packages(c, &pkgs)?;
            Ok(())
        })
        .await?;
    Ok(GroupReport::ok("packages", n))
}
