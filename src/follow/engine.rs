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
    Action { ok: bool, message: String },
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
    dbs: HashMap<u64, Db>,
    dirty: BTreeSet<u64>,
    last_materialize: Option<Instant>,
    mine: HashSet<(u64, Kind, i64)>,
    watched: HashMap<i64, JoinHandle<()>>,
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
        let mut dbs = HashMap::new();
        let mut mine = HashSet::new();
        for t in &targets {
            let Some(root) = &t.root else { continue };
            let Ok(store) = crate::store::Store::open(&root.join(".gled/gled.db")) else {
                continue;
            };
            if let Some(me) = &cfg.me {
                mine.extend(
                    mine_index(&store, me)
                        .into_iter()
                        .map(|(k, iid)| (t.id, k, iid)),
                );
            }
            dbs.insert(t.id, Db::new(store));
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
            watched: HashMap::new(),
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
        loop {
            let started = Instant::now();
            let mut out = Vec::new();
            let mut last_error = None;
            if let Err(e) = self.poll(&mut out).await {
                last_error = Some(e);
            }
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
                let cmd = match cmds.as_mut() {
                    Some(rx) => tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => None,
                        c = rx.recv() => match c {
                            Some(c) => Some(c),
                            None => { cmds = None; continue; }
                        },
                    },
                    None => {
                        tokio::time::sleep_until(deadline).await;
                        None
                    }
                };
                match cmd {
                    None => break,
                    Some(Command::Wake) => break,
                    Some(Command::Shutdown) => {
                        self.shutdown().await;
                        return;
                    }
                    Some(Command::WatchJob { project_id, job_id }) => {
                        self.watch_job(project_id, job_id, tx.clone())
                    }
                    Some(Command::UnwatchJob(id)) => {
                        if let Some(h) = self.watched.remove(&id) {
                            h.abort();
                        }
                    }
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
        self.shutdown().await;
    }

    async fn shutdown(&mut self) {
        for (_, h) in self.watched.drain() {
            h.abort();
        }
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
        if self.first {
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
                if self.first && at.is_some_and(|t| t < self.cutoff) {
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
                && let Some(db) = self.dbs.get(&pid).cloned()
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
        let Some(db) = self.dbs.get(&pid).cloned() else {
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
                self.dbs.get(&pid).cloned(),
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

    /// Follow a job's log: poll the trace every 3 s while it runs, then once more.
    fn watch_job(&mut self, pid: u64, job_id: i64, tx: mpsc::Sender<Msg>) {
        if self.watched.contains_key(&job_id) {
            return;
        }
        let client = self.client.clone();
        let handle = tokio::spawn(async move {
            let mut last_len = usize::MAX;
            let mut last_status = String::new();
            loop {
                let status = match client.send(&a::job(pid, job_id)).await {
                    Ok(r) => r.body["status"].as_str().unwrap_or("").to_string(),
                    Err(e) => {
                        let _ = tx.send(Msg::Warning(format!("job {job_id}: {e}"))).await;
                        return;
                    }
                };
                let text = client
                    .get_text(&a::job_trace(pid, job_id))
                    .await
                    .unwrap_or_default();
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
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });
        self.watched.insert(job_id, handle);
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
        if let Some(db) = self.dbs.get(&pid).cloned() {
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
