//! The polling engine behind `gled follow` (ADR-0016): an activity feed, pipelines and jobs,
//! deployments, job-log watchers, and write-through persistence into the workspace DBs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{Ctx, FollowEvent, Kind, State, from_deployment, from_event, from_job, from_pipeline};
use crate::api::endpoints::{actions as a, data as ep};
use crate::api::{Client, RateLimitInfo, Request};
use crate::doc;
use crate::doc::build::BuildOptions;
use crate::store::data;
use crate::sync::Db;

/// A project the engine watches.
#[derive(Debug, Clone)]
pub struct Target {
    pub id: u64,
    pub path: String,
    /// Workspace root for persistence (`None`: not initialized locally).
    pub root: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub interval: Duration,
    pub since: Duration,
    pub write: bool,
    pub me: Option<String>,
    /// GitLab web URL without a trailing slash.
    pub web: String,
    /// Use `GET /events?scope=all` (group/instance) instead of the project feed.
    pub feed_all: bool,
    pub build: BuildOptions,
}

/// Engine health for the header / stderr.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Status {
    pub tick: u64,
    pub requests: u64,
    pub rate: Option<RateLimitInfo>,
    pub projects: usize,
    pub polled: usize,
    pub active_pipelines: usize,
    pub last_error: Option<String>,
    pub websocket: bool,
}

/// A job log snapshot (the full text so far).
#[derive(Debug, Clone)]
pub struct LogChunk {
    pub job_id: i64,
    pub text: String,
    pub status: String,
    pub finished: bool,
}

/// Messages to the UI / printer.
#[derive(Debug, Clone)]
pub enum Msg {
    Events(Vec<FollowEvent>),
    Status(Status),
    Warning(String),
    Log(LogChunk),
    /// A job-log fetch failed; `retrying`: the watcher keeps trying (else it stopped).
    LogError {
        job_id: i64,
        error: String,
        retrying: bool,
    },
    Action {
        ok: bool,
        message: String,
    },
}

/// Server-changing requests from the TUI (ADR-0016 "full actions"; confirmed by the UI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionReq {
    RetryJob(u64, i64),
    CancelJob(u64, i64),
    RetryPipeline(u64, i64),
    CancelPipeline(u64, i64),
    Approve(u64, i64),
    Unapprove(u64, i64),
    Merge {
        pid: u64,
        iid: i64,
        squash: bool,
        remove_source_branch: bool,
    },
    Comment {
        pid: u64,
        on: Kind,
        iid: i64,
        body: String,
    },
    RunPipeline {
        pid: u64,
        git_ref: String,
        vars: Vec<(String, String)>,
    },
}

/// Commands from the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    WatchJob {
        project_id: u64,
        job_id: i64,
    },
    UnwatchJob(i64),
    /// Poll now (e.g. after an action or a WebSocket wake-up).
    Wake,
    /// Write pending files and stop.
    Shutdown,
    Act(ActionReq),
}

/// Statuses after which a job/pipeline no longer changes.
fn finished(status: &str) -> bool {
    !State::from_ci(status).active()
}

pub struct Engine {
    client: Client,
    cfg: Config,
    targets: Vec<Target>,
    index: HashMap<u64, usize>,
    hwm: Option<i64>,
    first: bool,
    cutoff: jiff::Timestamp,
    ci_seen: HashMap<String, String>,
    /// Active pipeline id -> project id.
    active: BTreeMap<i64, u64>,
    pipelines_after: HashMap<u64, String>,
    rr: usize,
    tick: u64,
    dbs: Dbs,
    dirty: BTreeSet<u64>,
    last_materialize: Option<Instant>,
    mine: HashSet<(u64, Kind, i64)>,
    websocket: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// `(kind, iid)` of MRs/issues where `me` is author, assignee or reviewer.
fn mine_index(store: &crate::store::Store, me: &str) -> Vec<(Kind, i64)> {
    let sql = "SELECT 'mr', m.iid FROM merge_requests m JOIN users u ON u.username = ?1
               WHERE m.deleted_at IS NULL AND (m.author_id = u.id
                 OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = u.id)
                 OR EXISTS (SELECT 1 FROM mr_reviewers r WHERE r.mr_id = m.id AND r.user_id = u.id))
               UNION ALL
               SELECT 'issue', i.iid FROM issues i JOIN users u ON u.username = ?1
               WHERE i.deleted_at IS NULL AND (i.author_id = u.id
                 OR EXISTS (SELECT 1 FROM issue_assignees a WHERE a.issue_id = i.id AND a.user_id = u.id))";
    let Ok(mut stmt) = store.conn().prepare(sql) else {
        return Vec::new();
    };
    let rows = stmt.query_map([me], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)));
    match rows {
        Ok(rows) => rows
            .flatten()
            .map(|(k, iid)| (if k == "mr" { Kind::Mr } else { Kind::Issue }, iid))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Normalizer context for a target (a free function so it borrows only the config).
fn ctx<'a>(
    cfg: &'a Config,
    t: &'a Target,
    mine: &'a (dyn Fn(Kind, i64) -> bool + Sync),
) -> Ctx<'a> {
    Ctx {
        project: &t.path,
        project_id: t.id,
        web: &cfg.web,
        me: cfg.me.as_deref(),
        mine,
    }
}

impl Engine {
    pub fn new(client: Client, cfg: Config, targets: Vec<Target>) -> Self {
        let index = targets.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let cutoff = jiff::Timestamp::now()
            .checked_sub(
                jiff::SignedDuration::try_from(cfg.since)
                    .unwrap_or(jiff::SignedDuration::from_hours(1)),
            )
            .unwrap_or_else(|_| jiff::Timestamp::now());
        let dbs = Dbs::new(
            targets
                .iter()
                .filter_map(|t| Some((t.id, t.root.clone()?)))
                .collect(),
        );
        let mut mine = HashSet::new();
        if let Some(me) = &cfg.me {
            // One store at a time: a group or instance root may hold hundreds of projects.
            for (pid, root) in &dbs.roots {
                let Ok(store) = crate::store::Store::open(&Dbs::path(root)) else {
                    continue;
                };
                mine.extend(
                    mine_index(&store, me)
                        .into_iter()
                        .map(|(k, iid)| (*pid, k, iid)),
                );
            }
        }
        Self {
            client,
            cfg,
            targets,
            index,
            hwm: None,
            first: true,
            cutoff,
            ci_seen: HashMap::new(),
            active: BTreeMap::new(),
            pipelines_after: HashMap::new(),
            rr: 0,
            tick: 0,
            dbs,
            dirty: BTreeSet::new(),
            last_materialize: None,
            mine,
            websocket: None,
        }
    }

    /// Report this WebSocket connection state in [`Status`].
    pub fn set_websocket(&mut self, connected: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.websocket = Some(connected);
    }

    fn target(&self, pid: u64) -> Option<&Target> {
        self.index.get(&pid).map(|i| &self.targets[*i])
    }

    /// Run until the receiver of `tx` is dropped.
    pub async fn run(mut self, tx: mpsc::Sender<Msg>, mut cmds: Option<mpsc::Receiver<Command>>) {
        let mut logs = Watchers::new(self.client.clone(), tx.clone());
        // Commands that arrived during a poll and wait for it to end.
        let mut queued: std::collections::VecDeque<Command> = std::collections::VecDeque::new();
        loop {
            let started = Instant::now();
            let requests = self.client.request_count();
            tracing::debug!("poll #{}: start", self.tick);
            let mut out = Vec::new();
            let mut last_error = None;
            // Job logs open while a (possibly slow) poll runs; other commands wait for it.
            let polled = {
                let poll = self.poll(&mut out);
                tokio::pin!(poll);
                loop {
                    tokio::select! {
                        r = &mut poll => break r,
                        c = next_cmd(&mut cmds) => match c {
                            Command::WatchJob { project_id, job_id } => logs.watch(project_id, job_id),
                            Command::UnwatchJob(id) => logs.unwatch(id),
                            other => queued.push_back(other),
                        },
                    }
                }
            };
            if let Err(e) = polled {
                tracing::debug!("poll #{}: {e}", self.tick);
                last_error = Some(e);
            }
            tracing::debug!(
                "poll #{}: done in {} ms, {} events, {} requests",
                self.tick,
                started.elapsed().as_millis(),
                out.len(),
                self.client.request_count() - requests
            );
            self.materialize(false).await;
            // One batch mixes sources (feed, pipelines, jobs); show it in time order.
            out.sort_by_cached_key(|e| e.at.parse::<jiff::Timestamp>().ok());
            if !out.is_empty() && tx.send(Msg::Events(out)).await.is_err() {
                break;
            }
            let status = Status {
                tick: self.tick,
                requests: self.client.request_count(),
                rate: self.client.rate_limit(),
                projects: self.targets.len(),
                polled: 0,
                active_pipelines: self.active.len(),
                last_error,
                websocket: self
                    .websocket
                    .as_ref()
                    .is_some_and(|w| w.load(std::sync::atomic::Ordering::Relaxed)),
            };
            if tx.send(Msg::Status(status)).await.is_err() {
                break;
            }
            // Wait for the next tick, handling commands meanwhile.
            let deadline = tokio::time::Instant::from_std(started + self.cfg.interval);
            loop {
                let cmd = match queued.pop_front() {
                    Some(c) => Some(c),
                    None => tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => None,
                        c = next_cmd(&mut cmds) => Some(c),
                    },
                };
                match cmd {
                    None => break,
                    Some(Command::Wake) => {
                        tracing::debug!("wake-up: polling now");
                        break;
                    }
                    Some(Command::Shutdown) => {
                        logs.stop_all();
                        self.shutdown().await;
                        return;
                    }
                    Some(Command::WatchJob { project_id, job_id }) => {
                        logs.watch(project_id, job_id)
                    }
                    Some(Command::UnwatchJob(id)) => logs.unwatch(id),
                    Some(Command::Act(req)) => {
                        let (ok, message) = self.act(req).await;
                        if tx.send(Msg::Action { ok, message }).await.is_err() {
                            return;
                        }
                        break; // poll right away to show the effect
                    }
                }
            }
            self.tick += 1;
        }
        logs.stop_all();
        self.shutdown().await;
    }

    async fn shutdown(&mut self) {
        self.materialize(true).await;
    }

    /// One polling round.
    async fn poll(&mut self, out: &mut Vec<FollowEvent>) -> Result<(), String> {
        let mut errors = Vec::new();
        let active_projects = match self.feed(out).await {
            Ok(p) => p,
            Err(e) => {
                errors.push(e);
                BTreeSet::new()
            }
        };
        for pid in self.ci_projects(&active_projects) {
            if let Err(e) = self.ci(pid, out).await {
                errors.push(e);
            }
        }
        if !self.cfg.feed_all
            && (self.first || self.tick.is_multiple_of(6))
            && let Some(t) = self.targets.first().cloned()
            && let Err(e) = self.deployments(&t, out).await
        {
            errors.push(e);
        }
        self.first = false;
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    /// The activity feed; returns the projects that had events.
    async fn feed(&mut self, out: &mut Vec<FollowEvent>) -> Result<BTreeSet<u64>, String> {
        let mut req = if self.cfg.feed_all {
            Request::get("events").query("scope", "all")
        } else {
            Request::get(format!("projects/{}/events", self.targets[0].id))
        };
        req = req.query("sort", "desc").query("per_page", 100);
        // Until the first feed event is seen (no high-water mark yet), `--since` bounds the
        // feed. Not only on the first poll: a quiet start used to pull 500 old events next.
        if self.hwm.is_none() {
            // `after` has day granularity (exclusive): the day before the cutoff.
            let day = self
                .cutoff
                .to_zoned(jiff::tz::TimeZone::UTC)
                .date()
                .yesterday()
                .map_err(|e| e.to_string())?;
            req = req.query("after", day.to_string());
        }
        let mut pager = self.client.pager(req);
        let mut fresh = Vec::new();
        let mut pages = 0;
        'pages: while let Some(page) = pager
            .next_page()
            .await
            .map_err(|e| format!("events: {e}"))?
        {
            pages += 1;
            for ev in page {
                let id = ev.get("id").and_then(Value::as_i64).unwrap_or(0);
                if self.hwm.is_some_and(|h| id <= h) {
                    break 'pages;
                }
                let at: Option<jiff::Timestamp> = ev
                    .get("created_at")
                    .and_then(Value::as_str)
                    .and_then(|t| t.parse().ok());
                if self.hwm.is_none() && at.is_some_and(|t| t < self.cutoff) {
                    break 'pages;
                }
                fresh.push(ev);
            }
            if pages >= 5 {
                break;
            }
        }
        fresh.sort_by_key(|e| e.get("id").and_then(Value::as_i64).unwrap_or(0));
        let mut projects = BTreeSet::new();
        let mut refresh = Vec::new();
        for ev in &fresh {
            let id = ev.get("id").and_then(Value::as_i64).unwrap_or(0);
            self.hwm = Some(self.hwm.map_or(id, |h| h.max(id)));
            let pid = ev
                .get("project_id")
                .and_then(Value::as_u64)
                .unwrap_or(self.targets[0].id);
            let Some(t) = self.target(pid).cloned() else {
                continue;
            };
            let mine = |k: Kind, iid: i64| self.mine.contains(&(pid, k, iid));
            let Some(e) = from_event(&ctx(&self.cfg, &t, &mine), ev) else {
                continue;
            };
            projects.insert(pid);
            if self.cfg.write && !self.first {
                let item = match (e.kind, e.on, e.iid) {
                    (Kind::Mr | Kind::Issue, _, Some(iid)) => Some((pid, e.kind, iid)),
                    (Kind::Comment, Some(on), Some(iid)) => Some((pid, on, iid)),
                    _ => None,
                };
                refresh.extend(item);
            }
            out.push(e);
        }
        refresh.sort();
        refresh.dedup();
        for (pid, kind, iid) in refresh {
            self.refresh_item(pid, kind, iid).await;
        }
        Ok(projects)
    }

    /// Projects whose CI to poll this tick (bounded by the request budget).
    fn ci_projects(&mut self, active: &BTreeSet<u64>) -> Vec<u64> {
        if !self.cfg.feed_all {
            return vec![self.targets[0].id];
        }
        let mut set: BTreeSet<u64> = active.clone();
        set.extend(self.active.values().copied());
        let per_min = self
            .client
            .rate_limit()
            .map(|r| (r.limit as f64 * 0.3).max(60.0))
            .unwrap_or(600.0);
        let per_tick = (per_min * self.cfg.interval.as_secs_f64() / 60.0).floor() as usize;
        let k = per_tick
            .saturating_sub(1 + self.active.len())
            .clamp(1, self.targets.len().max(1));
        for _ in 0..k {
            if self.targets.is_empty() {
                break;
            }
            let t = &self.targets[self.rr % self.targets.len()];
            set.insert(t.id);
            self.rr += 1;
        }
        set.into_iter().collect()
    }

    async fn ci(&mut self, pid: u64, out: &mut Vec<FollowEvent>) -> Result<(), String> {
        let Some(t) = self.target(pid).cloned() else {
            return Ok(());
        };
        let after = self
            .pipelines_after
            .get(&pid)
            .cloned()
            .unwrap_or_else(|| self.cutoff.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
        let list = self
            .client
            .send(&ep::pipelines(pid, Some(&after), false).query("per_page", 100))
            .await
            .map_err(|e| format!("{}: pipelines: {e}", t.path))?
            .body;
        let list = list.as_array().cloned().unwrap_or_default();
        if let Some(max) = list
            .iter()
            .filter_map(|p| p.get("updated_at").and_then(Value::as_str))
            .max()
        {
            let next = crate::sync::minus_minutes(max, 1).unwrap_or_else(|| max.to_string());
            self.pipelines_after.insert(pid, next);
        }
        // Pipelines needing a jobs fetch: changed ones, active ones of this project.
        let mut todo: BTreeMap<i64, Value> = BTreeMap::new();
        let recent: BTreeSet<i64> = {
            let mut ids: Vec<i64> = list.iter().filter_map(|p| p["id"].as_i64()).collect();
            ids.sort_unstable_by(|a, b| b.cmp(a));
            ids.into_iter().take(3).collect()
        };
        for p in &list {
            let Some(id) = p["id"].as_i64() else { continue };
            let status = p["status"].as_str().unwrap_or("");
            let fp = format!("{status}|{}", p["updated_at"].as_str().unwrap_or(""));
            let changed = self.ci_seen.get(&format!("pipeline:{id}")) != Some(&fp);
            if !finished(status) {
                self.active.insert(id, pid);
            }
            if changed && (!self.first || !finished(status) || recent.contains(&id)) {
                todo.insert(id, p.clone());
            } else if changed {
                // First round, old finished pipeline: show it without fetching jobs.
                self.ci_seen.insert(format!("pipeline:{id}"), fp);
                let mine = |_: Kind, _: i64| false;
                out.extend(from_pipeline(&ctx(&self.cfg, &t, &mine), p, None));
            }
        }
        for (&id, &p) in self.active.iter() {
            if p == pid && !todo.contains_key(&id) {
                todo.insert(id, Value::Null);
            }
        }
        for (id, listed) in todo {
            let jobs = match self
                .client
                .pager(ep::pipeline_jobs(pid, id).query("include_retried", "false"))
                .all()
                .await
            {
                Ok(j) => j,
                Err(e) => return Err(format!("{}: jobs of #{id}: {e}", t.path)),
            };
            let pipeline = if listed.is_null() {
                match self.client.send(&ep::pipeline(pid, id)).await {
                    Ok(r) => r.body,
                    Err(e) => return Err(format!("{}: pipeline #{id}: {e}", t.path)),
                }
            } else {
                listed
            };
            let status = pipeline["status"].as_str().unwrap_or("").to_string();
            let done = jobs
                .iter()
                .filter(|j| finished(j["status"].as_str().unwrap_or("")))
                .count();
            let mine = |_: Kind, _: i64| false;
            let c = ctx(&self.cfg, &t, &mine);
            let mut events = Vec::new();
            for j in &jobs {
                let Some(jid) = j["id"].as_i64() else {
                    continue;
                };
                let fp = format!(
                    "{}|{}|{}",
                    j["status"].as_str().unwrap_or(""),
                    j["started_at"],
                    j["finished_at"]
                );
                let key = format!("job:{jid}");
                if self.ci_seen.get(&key) != Some(&fp) {
                    events.extend(from_job(&c, j));
                    self.ci_seen.insert(key, fp);
                }
            }
            let fp = format!(
                "{status}|{}|{done}/{}",
                pipeline["updated_at"].as_str().unwrap_or(""),
                jobs.len()
            );
            let pkey = format!("pipeline:{id}");
            if self.ci_seen.get(&pkey) != Some(&fp) {
                events.extend(from_pipeline(&c, &pipeline, Some((done, jobs.len()))));
                self.ci_seen.insert(pkey, fp);
            }
            out.extend(events);
            if finished(&status) {
                self.active.remove(&id);
            }
            if self.cfg.write
                && let Some(db) = self.dbs.get(pid).await
            {
                let (pipeline, jobs) = (pipeline.clone(), jobs.clone());
                let res = db
                    .tx(move |c| {
                        let mut users = Vec::new();
                        data::collect_users(&pipeline, &mut users);
                        data::upsert_users(c, &users)?;
                        data::upsert_pipeline(c, &pipeline, false)?;
                        data::replace_jobs(c, id, "build", &jobs)?;
                        Ok(())
                    })
                    .await;
                if res.is_ok() {
                    self.dirty.insert(pid);
                }
            }
        }
        Ok(())
    }

    async fn deployments(&mut self, t: &Target, out: &mut Vec<FollowEvent>) -> Result<(), String> {
        let after = self.cutoff.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        let list = match self
            .client
            .send(&ep::deployments(t.id, Some(&after)).query("per_page", 50))
            .await
        {
            Ok(r) => r.body,
            Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404)) => return Ok(()),
            Err(e) => return Err(format!("{}: deployments: {e}", t.path)),
        };
        let mine = |_: Kind, _: i64| false;
        let c = ctx(&self.cfg, t, &mine);
        let mut new = Vec::new();
        for d in list.as_array().into_iter().flatten() {
            let Some(id) = d["id"].as_i64() else { continue };
            let fp = format!(
                "{}|{}",
                d["status"].as_str().unwrap_or(""),
                d["updated_at"].as_str().unwrap_or("")
            );
            let key = format!("deploy:{id}");
            if self.ci_seen.get(&key) != Some(&fp) {
                new.extend(from_deployment(&c, d));
                self.ci_seen.insert(key, fp);
            }
        }
        out.extend(new);
        Ok(())
    }

    /// Refresh an MR/issue (and its discussions) into its workspace DB.
    async fn refresh_item(&mut self, pid: u64, kind: Kind, iid: i64) {
        let Some(db) = self.dbs.get(pid).await else {
            return;
        };
        let dk = match kind {
            Kind::Mr => doc::Kind::Mr,
            Kind::Issue => doc::Kind::Issue,
            _ => return,
        };
        let Ok(f) = crate::actions::fetch_item(&self.client, pid, dk, iid).await else {
            return;
        };
        let me = self.cfg.me.clone();
        let res = db
            .run(move |s| {
                crate::actions::store_item(s.conn(), &f)?;
                Ok(me.map(|m| mine_index(s, &m)).unwrap_or_default())
            })
            .await;
        if let Ok(mine) = res {
            self.mine.retain(|(p, _, _)| *p != pid);
            self.mine.extend(mine.into_iter().map(|(k, i)| (pid, k, i)));
            self.dirty.insert(pid);
        }
    }

    /// Re-materialize files of changed workspaces, at most every 15 s unless `force`.
    async fn materialize(&mut self, force: bool) {
        let recent = self
            .last_materialize
            .is_some_and(|t| t.elapsed() < Duration::from_secs(15));
        if self.dirty.is_empty() || (recent && !force) {
            return;
        }
        for pid in std::mem::take(&mut self.dirty) {
            let (Some(db), Some(root)) = (
                self.dbs.get(pid).await,
                self.target(pid).and_then(|t| t.root.clone()),
            ) else {
                continue;
            };
            let build = self.cfg.build;
            let _ = db
                .run(move |s| {
                    crate::files::materialize(&root, s, crate::workspace::Kind::Project, build)
                        .map_err(|e| crate::sync::SyncError::Other(e.to_string()))
                })
                .await;
        }
        self.last_materialize = Some(Instant::now());
    }

    /// Execute a confirmed action; returns (ok, message).
    async fn act(&mut self, req: ActionReq) -> (bool, String) {
        use crate::api::endpoints::write as w;
        let (pid, desc, request) = match &req {
            ActionReq::RetryJob(p, id) => (*p, format!("retry job #{id}"), a::job_retry(*p, *id)),
            ActionReq::CancelJob(p, id) => {
                (*p, format!("cancel job #{id}"), a::job_cancel(*p, *id))
            }
            ActionReq::RetryPipeline(p, id) => (
                *p,
                format!("retry pipeline #{id}"),
                a::pipeline_retry(*p, *id),
            ),
            ActionReq::CancelPipeline(p, id) => (
                *p,
                format!("cancel pipeline #{id}"),
                a::pipeline_cancel(*p, *id),
            ),
            ActionReq::Approve(p, iid) => {
                (*p, format!("approve !{iid}"), a::approve(*p, *iid, None))
            }
            ActionReq::Unapprove(p, iid) => {
                (*p, format!("unapprove !{iid}"), a::unapprove(*p, *iid))
            }
            ActionReq::Merge {
                pid,
                iid,
                squash,
                remove_source_branch,
            } => (
                *pid,
                format!("merge !{iid}"),
                w::merge(
                    *pid,
                    *iid,
                    serde_json::json!({"squash": squash, "should_remove_source_branch": remove_source_branch}),
                ),
            ),
            ActionReq::Comment { pid, on, iid, body } => {
                let n = if *on == Kind::Mr {
                    w::Noteable::MergeRequest
                } else {
                    w::Noteable::Issue
                };
                let sigil = if *on == Kind::Mr { "!" } else { "#" };
                (
                    *pid,
                    format!("comment on {sigil}{iid}"),
                    w::create_note(*pid, n, *iid, body),
                )
            }
            ActionReq::RunPipeline { pid, git_ref, vars } => (
                *pid,
                format!("run pipeline on {git_ref}"),
                a::pipeline_create(*pid, git_ref, vars),
            ),
        };
        let result = self.client.send(&request).await;
        let (ok, message) = match &result {
            Ok(_) => (true, format!("done: {desc}")),
            Err(e) => (false, format!("{desc} failed: {e}")),
        };
        if let Some(db) = self.dbs.get(pid).await {
            let (entity, method, res) = (
                desc.clone(),
                request.method.to_string(),
                if ok {
                    "ok".to_string()
                } else {
                    message.clone()
                },
            );
            let _ = db
                .run(move |s| {
                    s.conn().execute(
                        "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, 'follow', ?2, ?3, ?4)",
                        rusqlite::params![jiff::Timestamp::now().to_string(), entity, method, res],
                    )?;
                    Ok(())
                })
                .await;
        }
        match req {
            ActionReq::Approve(p, iid)
            | ActionReq::Unapprove(p, iid)
            | ActionReq::Merge { pid: p, iid, .. }
                if ok && self.cfg.write =>
            {
                self.refresh_item(p, Kind::Mr, iid).await;
            }
            ActionReq::Comment { pid, on, iid, .. } if ok && self.cfg.write => {
                self.refresh_item(pid, on, iid).await
            }
            _ => {}
        }
        (ok, message)
    }
}

/// Workspace DBs kept open at once. Each holds 3 file descriptors (database, WAL, shared
/// memory), and macOS allows 256 per process by default (plan 0024).
const MAX_OPEN_DBS: usize = 16;

/// The watched projects' workspace DBs, opened on demand; the least recently used one is closed
/// when more than [`MAX_OPEN_DBS`] would be open.
struct Dbs {
    roots: HashMap<u64, PathBuf>,
    /// Least recently used first.
    open: std::collections::VecDeque<(u64, Db)>,
}

impl Dbs {
    fn new(roots: HashMap<u64, PathBuf>) -> Self {
        Self {
            roots,
            open: std::collections::VecDeque::new(),
        }
    }

    fn path(root: &std::path::Path) -> PathBuf {
        root.join(".gled/gled.db")
    }

    /// The DB of project `pid`, if it has a workspace that opens.
    async fn get(&mut self, pid: u64) -> Option<Db> {
        if let Some(i) = self.open.iter().position(|(p, _)| *p == pid) {
            let e = self.open.remove(i)?;
            let db = e.1.clone();
            self.open.push_back(e);
            return Some(db);
        }
        let path = Self::path(self.roots.get(&pid)?);
        let store = tokio::task::spawn_blocking(move || crate::store::Store::open(&path))
            .await
            .ok()?
            .ok()?;
        if self.open.len() >= MAX_OPEN_DBS {
            // Tasks still using it keep their clone; the file closes when they finish.
            self.open.pop_front();
        }
        let db = Db::new(store);
        self.open.push_back((pid, db.clone()));
        Some(db)
    }
}

/// The next UI command; never resolves once the UI's sender is gone.
async fn next_cmd(cmds: &mut Option<mpsc::Receiver<Command>>) -> Command {
    loop {
        match cmds {
            Some(rx) => match rx.recv().await {
                Some(c) => return c,
                None => *cmds = None,
            },
            None => std::future::pending().await,
        }
    }
}

/// Deadline of one job-log fetch (status and trace, retries included), plan 0023.
pub const LOG_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Pause between job-log fetches while the job runs (and after a failed fetch).
const LOG_EVERY: Duration = Duration::from_secs(3);

/// Job-log watchers by job id. Kept outside [`Engine`] so the UI's commands reach it while a
/// poll runs.
struct Watchers {
    client: Client,
    tx: mpsc::Sender<Msg>,
    tasks: HashMap<i64, JoinHandle<()>>,
}

impl Watchers {
    fn new(client: Client, tx: mpsc::Sender<Msg>) -> Self {
        Self {
            client,
            tx,
            tasks: HashMap::new(),
        }
    }

    /// Start watching, unless a watcher for the job still runs (a stopped one is replaced).
    fn watch(&mut self, pid: u64, job_id: i64) {
        if self.tasks.get(&job_id).is_some_and(|h| !h.is_finished()) {
            tracing::debug!("job {job_id}: already watched");
            return;
        }
        tracing::debug!("job {job_id}: watching the log (project {pid})");
        let handle = tokio::spawn(watch_log(
            self.client.clone(),
            pid,
            job_id,
            self.tx.clone(),
            LOG_FETCH_TIMEOUT,
            LOG_EVERY,
        ));
        self.tasks.insert(job_id, handle);
    }

    fn unwatch(&mut self, job_id: i64) {
        if let Some(h) = self.tasks.remove(&job_id) {
            tracing::debug!("job {job_id}: stopped watching");
            h.abort();
        }
    }

    fn stop_all(&mut self) {
        for (_, h) in self.tasks.drain() {
            h.abort();
        }
    }
}

/// A failed job-log fetch: the message, and whether retrying can help.
#[derive(Debug, PartialEq, Eq)]
struct LogFailure {
    error: String,
    retry: bool,
}

/// 401/403/404 won't change by asking again.
fn permanent(e: &crate::api::ApiError) -> bool {
    matches!(e.status().map(|s| s.as_u16()), Some(401 | 403 | 404))
}

/// Follow a job's log: fetch status and trace every `every` while the job runs, then once more.
/// Each fetch must finish within `deadline`; failures go to the UI as [`Msg::LogError`].
async fn watch_log(
    client: Client,
    pid: u64,
    job_id: i64,
    tx: mpsc::Sender<Msg>,
    deadline: Duration,
    every: Duration,
) {
    let mut last_len = usize::MAX;
    let mut last_status = String::new();
    loop {
        match fetch_log(&client, pid, job_id, deadline).await {
            Ok((status, text)) => {
                let done = finished(&status);
                if text.len() != last_len || status != last_status || done {
                    last_len = text.len();
                    last_status = status.clone();
                    let chunk = LogChunk {
                        job_id,
                        text,
                        status,
                        finished: done,
                    };
                    if tx.send(Msg::Log(chunk)).await.is_err() || done {
                        return;
                    }
                }
            }
            Err(f) => {
                let next = if f.retry { "retrying" } else { "giving up" };
                tracing::debug!("job {job_id}: {}; {next}", f.error);
                let msg = Msg::LogError {
                    job_id,
                    error: f.error,
                    retrying: f.retry,
                };
                if tx.send(msg).await.is_err() || !f.retry {
                    return;
                }
            }
        }
        tokio::time::sleep(every).await;
    }
}

/// One fetch of a job's status and trace, within `deadline`.
async fn fetch_log(
    client: &Client,
    pid: u64,
    job_id: i64,
    deadline: Duration,
) -> Result<(String, String), LogFailure> {
    let started = Instant::now();
    let late = |what: &str| LogFailure {
        error: format!("{what}: no answer within {}s", deadline.as_secs_f32()),
        retry: true,
    };
    let status = match tokio::time::timeout(deadline, client.send(&a::job(pid, job_id))).await {
        Err(_) => return Err(late("job status")),
        Ok(Err(e)) => {
            return Err(LogFailure {
                error: format!("job status: {e}"),
                retry: !permanent(&e),
            });
        }
        Ok(Ok(r)) => r.body["status"].as_str().unwrap_or("").to_string(),
    };
    tracing::debug!(
        "job {job_id}: status {status} ({} ms)",
        started.elapsed().as_millis()
    );
    let left = deadline.saturating_sub(started.elapsed());
    let text = match tokio::time::timeout(left, client.get_text(&a::job_trace(pid, job_id))).await {
        Err(_) => return Err(late("job log")),
        // No trace (yet): an empty log.
        Ok(Err(e)) if e.status().map(|s| s.as_u16()) == Some(404) => String::new(),
        Ok(Err(e)) => {
            return Err(LogFailure {
                error: format!("job log: {e}"),
                retry: !permanent(&e),
            });
        }
        Ok(Ok(t)) => t,
    };
    tracing::debug!(
        "job {job_id}: log {} bytes ({} ms)",
        text.len(),
        started.elapsed().as_millis()
    );
    Ok((status, text))
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::api::ClientOptions;
    use crate::secret::Secret;

    const JOB: &str = "/api/v4/projects/7/jobs/9";
    const TRACE: &str = "/api/v4/projects/7/jobs/9/trace";

    fn client(server: &MockServer) -> Client {
        let mut opts = ClientOptions::new(server.uri(), Secret::new("t"));
        opts.retry.max_attempts = 1;
        Client::new(opts).unwrap()
    }

    async fn job(server: &MockServer, r: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(JOB))
            .respond_with(r)
            .with_priority(1)
            .mount(server)
            .await;
    }

    async fn trace(server: &MockServer, r: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(TRACE))
            .respond_with(r)
            .with_priority(1)
            .mount(server)
            .await;
    }

    /// The first message of a watcher, then stop it.
    async fn first(server: &MockServer, deadline: Duration) -> Msg {
        let (tx, mut rx) = mpsc::channel(8);
        let h = tokio::spawn(watch_log(
            client(server),
            7,
            9,
            tx,
            deadline,
            Duration::from_millis(10),
        ));
        let m = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("a message within 10s")
            .expect("the watcher sends before it ends");
        h.abort();
        m
    }

    #[tokio::test]
    async fn workspace_dbs_open_on_demand_and_stay_bounded() {
        // Regression (plan 0024): one DB per project stayed open, 3 descriptors each, and a group
        // with ~80 initialized projects ran out of macOS's 256 file descriptors.
        let dir = tempfile::tempdir().unwrap();
        let targets: Vec<Target> = (1..=40)
            .map(|id| {
                let root = dir.path().join(format!("p{id}"));
                std::fs::create_dir_all(root.join(".gled")).unwrap();
                drop(crate::store::Store::open(&Dbs::path(&root)).unwrap());
                Target {
                    id,
                    path: format!("acme/p{id}"),
                    root: Some(root),
                }
            })
            .collect();
        let server = MockServer::start().await;
        let cfg = Config {
            interval: Duration::from_secs(60),
            since: Duration::from_secs(3600),
            write: true,
            me: Some("alice".into()),
            web: server.uri(),
            feed_all: true,
            build: BuildOptions::default(),
        };
        let mut engine = Engine::new(client(&server), cfg, targets);
        assert!(engine.dbs.open.is_empty(), "nothing stays open after start");
        for pid in 1..=40 {
            assert!(engine.dbs.get(pid).await.is_some(), "project {pid}");
            assert!(engine.dbs.open.len() <= MAX_OPEN_DBS);
        }
        // The most recently used stay open and are reused.
        assert_eq!(engine.dbs.open.back().map(|(p, _)| *p), Some(40));
        assert!(engine.dbs.get(40).await.is_some());
        assert_eq!(engine.dbs.open.len(), MAX_OPEN_DBS);
        assert!(engine.dbs.get(999).await.is_none(), "no workspace, no DB");
    }

    #[tokio::test]
    async fn quiet_start_does_not_pull_old_feed_events_later() {
        // Regression (plan 0025): with no feed event in the --since window, the first poll left
        // no high-water mark, and the next poll fetched the feed without the cutoff: up to 500 old
        // events, shown above newer ones.
        let server = MockServer::start().await;
        let old: Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/gitlab/web/events_all.json"
        ))
        .unwrap();
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(old))
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
            .with_priority(10)
            .mount(&server)
            .await;
        let cfg = Config {
            interval: Duration::from_millis(50),
            since: Duration::from_secs(3600),
            write: false,
            me: None,
            web: server.uri(),
            feed_all: false,
            build: BuildOptions::default(),
        };
        let targets = vec![Target {
            id: 1,
            path: "gled-e2e/web".into(),
            root: None,
        }];
        let engine = Engine::new(client(&server), cfg, targets);
        let (tx, mut rx) = mpsc::channel(64);
        let run = tokio::spawn(engine.run(tx, None));
        let mut ticks = 0;
        while ticks < 4 {
            match tokio::time::timeout(Duration::from_secs(10), rx.recv()).await {
                Ok(Some(Msg::Status(_))) => ticks += 1,
                Ok(Some(Msg::Events(evs))) => {
                    panic!(
                        "old events after a quiet start: {:?}",
                        evs.first().map(|e| &e.at)
                    )
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => panic!("the engine stopped polling"),
            }
        }
        run.abort();
    }

    #[tokio::test]
    async fn finished_job_sends_its_log() {
        let server = MockServer::start().await;
        job(
            &server,
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "success"})),
        )
        .await;
        trace(
            &server,
            ResponseTemplate::new(200).set_body_string("hello\n"),
        )
        .await;
        match first(&server, LOG_FETCH_TIMEOUT).await {
            Msg::Log(c) => {
                assert_eq!(
                    (c.job_id, c.text.as_str(), c.finished),
                    (9, "hello\n", true)
                );
            }
            m => panic!("unexpected {m:?}"),
        }
    }

    #[tokio::test]
    async fn forbidden_job_stops_the_watcher() {
        let server = MockServer::start().await;
        job(
            &server,
            ResponseTemplate::new(403)
                .set_body_json(serde_json::json!({"message": "403 Forbidden"})),
        )
        .await;
        let (tx, mut rx) = mpsc::channel(8);
        watch_log(
            client(&server),
            7,
            9,
            tx,
            LOG_FETCH_TIMEOUT,
            Duration::from_millis(10),
        )
        .await;
        match rx.recv().await {
            Some(Msg::LogError {
                job_id: 9,
                error,
                retrying: false,
            }) => {
                assert!(error.starts_with("job status:"), "{error}");
                assert!(error.contains("403"), "{error}");
            }
            m => panic!("unexpected {m:?}"),
        }
        assert!(rx.recv().await.is_none(), "the watcher ended");
    }

    #[tokio::test]
    async fn slow_job_hits_the_deadline_and_keeps_trying() {
        let server = MockServer::start().await;
        job(
            &server,
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({"status": "running"}))
                .set_delay(Duration::from_secs(3)),
        )
        .await;
        match first(&server, Duration::from_millis(200)).await {
            Msg::LogError {
                job_id: 9,
                error,
                retrying: true,
            } => {
                assert!(error.contains("no answer within 0.2s"), "{error}");
            }
            m => panic!("unexpected {m:?}"),
        }
    }

    #[tokio::test]
    async fn missing_trace_is_an_empty_log() {
        let server = MockServer::start().await;
        job(
            &server,
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "pending"})),
        )
        .await;
        trace(
            &server,
            ResponseTemplate::new(404)
                .set_body_json(serde_json::json!({"message": "404 Not Found"})),
        )
        .await;
        match first(&server, LOG_FETCH_TIMEOUT).await {
            Msg::Log(c) => assert_eq!((c.text.as_str(), c.finished), ("", false)),
            m => panic!("unexpected {m:?}"),
        }
    }

    #[tokio::test]
    async fn trace_server_error_is_retried() {
        let server = MockServer::start().await;
        job(
            &server,
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "running"})),
        )
        .await;
        trace(
            &server,
            ResponseTemplate::new(502).set_body_string("bad gateway"),
        )
        .await;
        match first(&server, LOG_FETCH_TIMEOUT).await {
            Msg::LogError {
                error,
                retrying: true,
                ..
            } => {
                assert!(error.starts_with("job log:"), "{error}");
            }
            m => panic!("unexpected {m:?}"),
        }
    }

    #[tokio::test]
    async fn job_log_opens_while_a_slow_poll_runs() {
        let server = MockServer::start().await;
        job(
            &server,
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": "success"})),
        )
        .await;
        trace(
            &server,
            ResponseTemplate::new(200).set_body_string("done\n"),
        )
        .await;
        // Everything the poll asks for answers slowly.
        Mock::given(wiremock::matchers::any())
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!([]))
                    .set_delay(Duration::from_secs(2)),
            )
            .with_priority(10)
            .mount(&server)
            .await;
        let cfg = Config {
            interval: Duration::from_secs(60),
            since: Duration::from_secs(3600),
            write: false,
            me: None,
            web: server.uri(),
            feed_all: false,
            build: BuildOptions::default(),
        };
        let targets = vec![Target {
            id: 7,
            path: "acme/web".into(),
            root: None,
        }];
        let engine = Engine::new(client(&server), cfg, targets);
        let (tx, mut rx) = mpsc::channel(64);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let started = Instant::now();
        let run = tokio::spawn(engine.run(tx, Some(cmd_rx)));
        cmd_tx
            .send(Command::WatchJob {
                project_id: 7,
                job_id: 9,
            })
            .await
            .unwrap();
        let m = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(m, Msg::Log(_)), "the log comes first, got {m:?}");
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
        run.abort();
    }
}
