//! The polling engine behind `gled follow` (ADR-0016): an activity feed, pipelines and jobs,
//! deployments, job-log watchers, and write-through persistence into the workspace DBs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{
    EventContext, FollowEvent, Kind, State, from_deployment, from_event, from_job, from_pipeline,
};
use crate::api::endpoints::{actions as a, read as ep};
use crate::api::{Client, RateLimit, Request};
use crate::doc;
use crate::doc::build::BuildOptions;
use crate::store::mirror;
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
    pub rate: Option<RateLimit>,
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
pub enum Message {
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
pub enum ActionRequest {
    RetryJob(u64, i64),
    CancelJob(u64, i64),
    RetryPipeline(u64, i64),
    CancelPipeline(u64, i64),
    Approve(u64, i64),
    Unapprove(u64, i64),
    Merge {
        project_id: u64,
        iid: i64,
        squash: bool,
        remove_source_branch: bool,
    },
    Comment {
        project_id: u64,
        on: Kind,
        iid: i64,
        body: String,
    },
    RunPipeline {
        project_id: u64,
        git_ref: String,
        variables: Vec<(String, String)>,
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
    Act(ActionRequest),
}

fn finished(status: &str) -> bool {
    !State::from_ci(status).active()
}

pub struct Engine {
    client: Client,
    config: Config,
    targets: Vec<Target>,
    index: HashMap<u64, usize>,
    last_event_id: Option<i64>,
    first: bool,
    cutoff: jiff::Timestamp,
    ci_seen: HashMap<String, String>,
    active: BTreeMap<i64, u64>,
    pipelines_after: HashMap<u64, String>,
    next_project: usize,
    tick: u64,
    dbs: Dbs,
    dirty: BTreeSet<u64>,
    last_materialize: Option<Instant>,
    mine: HashSet<(u64, Kind, i64)>,
    websocket: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

fn mine_index(store: &crate::store::Store, me: &str) -> Vec<(Kind, i64)> {
    let sql = "SELECT 'mr', m.iid FROM merge_requests m JOIN users u ON u.username = ?1
               WHERE m.deleted_at IS NULL AND (m.author_id = u.id
                 OR EXISTS (SELECT 1 FROM mr_assignees a WHERE a.mr_id = m.id AND a.user_id = u.id)
                 OR EXISTS (SELECT 1 FROM mr_reviewers r WHERE r.mr_id = m.id AND r.user_id = u.id))
               UNION ALL
               SELECT 'issue', i.iid FROM issues i JOIN users u ON u.username = ?1
               WHERE i.deleted_at IS NULL AND (i.author_id = u.id
                 OR EXISTS (SELECT 1 FROM issue_assignees a WHERE a.issue_id = i.id AND a.user_id = u.id))";
    let Ok(mut stmt) = store.connection().prepare(sql) else {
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

fn event_context<'a>(
    config: &'a Config,
    target: &'a Target,
    mine: &'a (dyn Fn(Kind, i64) -> bool + Sync),
) -> EventContext<'a> {
    EventContext {
        project: &target.path,
        project_id: target.id,
        web: &config.web,
        me: config.me.as_deref(),
        mine,
    }
}

impl Engine {
    pub fn new(client: Client, config: Config, targets: Vec<Target>) -> Self {
        let index = targets.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        let cutoff = jiff::Timestamp::now()
            .checked_sub(
                jiff::SignedDuration::try_from(config.since)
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
        if let Some(me) = &config.me {
            // One store at a time: a root can hold hundreds of projects (ADR-0021).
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
            config,
            targets,
            index,
            last_event_id: None,
            first: true,
            cutoff,
            ci_seen: HashMap::new(),
            active: BTreeMap::new(),
            pipelines_after: HashMap::new(),
            next_project: 0,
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

    fn target(&self, project_id: u64) -> Option<&Target> {
        self.index.get(&project_id).map(|i| &self.targets[*i])
    }

    /// Run until the receiver of `messages` is dropped.
    pub async fn run(
        mut self,
        messages: mpsc::Sender<Message>,
        mut commands: Option<mpsc::Receiver<Command>>,
    ) {
        let mut logs = Watchers::new(self.client.clone(), messages.clone());
        let mut queued: std::collections::VecDeque<Command> = std::collections::VecDeque::new();
        loop {
            let started = Instant::now();
            let requests = self.client.request_count();
            tracing::debug!("poll #{}: start", self.tick);
            let mut out = Vec::new();
            let mut last_error = None;
            // A poll can be slow, so job logs open during it; other commands wait (ADR-0021).
            let polled = {
                let poll = self.poll(&mut out);
                tokio::pin!(poll);
                loop {
                    tokio::select! {
                        r = &mut poll => break r,
                        c = next_command(&mut commands) => match c {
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
            // A batch mixes the feed, pipelines and jobs, so sort it by time (ADR-0021).
            out.sort_by_cached_key(|e| e.at.parse::<jiff::Timestamp>().ok());
            if !out.is_empty() && messages.send(Message::Events(out)).await.is_err() {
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
            if messages.send(Message::Status(status)).await.is_err() {
                break;
            }
            let deadline = tokio::time::Instant::from_std(started + self.config.interval);
            loop {
                let cmd = match queued.pop_front() {
                    Some(c) => Some(c),
                    None => tokio::select! {
                        _ = tokio::time::sleep_until(deadline) => None,
                        c = next_command(&mut commands) => Some(c),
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
                        if messages
                            .send(Message::Action { ok, message })
                            .await
                            .is_err()
                        {
                            return;
                        }
                        break;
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
        if !self.config.feed_all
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

    async fn feed(&mut self, out: &mut Vec<FollowEvent>) -> Result<BTreeSet<u64>, String> {
        let mut req = if self.config.feed_all {
            Request::get("events").query("scope", "all")
        } else {
            Request::get(format!("projects/{}/events", self.targets[0].id))
        };
        req = req.query("sort", "desc").query("per_page", 100);
        // Every poll before the first event needs the cutoff, not only the first poll (ADR-0021).
        if self.last_event_id.is_none() {
            // `after` is exclusive and counts whole days, so ask from the day before (SPEC-0001).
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
                if self.last_event_id.is_some_and(|h| id <= h) {
                    break 'pages;
                }
                let at: Option<jiff::Timestamp> = ev
                    .get("created_at")
                    .and_then(Value::as_str)
                    .and_then(|t| t.parse().ok());
                if self.last_event_id.is_none() && at.is_some_and(|t| t < self.cutoff) {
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
            self.last_event_id = Some(self.last_event_id.map_or(id, |h| h.max(id)));
            let pid = ev
                .get("project_id")
                .and_then(Value::as_u64)
                .unwrap_or(self.targets[0].id);
            let Some(t) = self.target(pid).cloned() else {
                continue;
            };
            let mine = |k: Kind, iid: i64| self.mine.contains(&(pid, k, iid));
            let Some(e) = from_event(&event_context(&self.config, &t, &mine), ev) else {
                continue;
            };
            projects.insert(pid);
            if self.config.write && !self.first {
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

    fn ci_projects(&mut self, active: &BTreeSet<u64>) -> Vec<u64> {
        if !self.config.feed_all {
            return vec![self.targets[0].id];
        }
        let mut set: BTreeSet<u64> = active.clone();
        set.extend(self.active.values().copied());
        let per_min = self
            .client
            .rate_limit()
            .map(|r| (r.limit as f64 * 0.3).max(60.0))
            .unwrap_or(600.0);
        let per_tick = (per_min * self.config.interval.as_secs_f64() / 60.0).floor() as usize;
        let k = per_tick
            .saturating_sub(1 + self.active.len())
            .clamp(1, self.targets.len().max(1));
        for _ in 0..k {
            if self.targets.is_empty() {
                break;
            }
            let t = &self.targets[self.next_project % self.targets.len()];
            set.insert(t.id);
            self.next_project += 1;
        }
        set.into_iter().collect()
    }

    async fn ci(&mut self, project_id: u64, out: &mut Vec<FollowEvent>) -> Result<(), String> {
        let Some(t) = self.target(project_id).cloned() else {
            return Ok(());
        };
        let after = self
            .pipelines_after
            .get(&project_id)
            .cloned()
            .unwrap_or_else(|| self.cutoff.strftime("%Y-%m-%dT%H:%M:%SZ").to_string());
        let list = self
            .client
            .send(&ep::pipelines(project_id, Some(&after), false).query("per_page", 100))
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
            self.pipelines_after.insert(project_id, next);
        }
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
                self.active.insert(id, project_id);
            }
            if changed && (!self.first || !finished(status) || recent.contains(&id)) {
                todo.insert(id, p.clone());
            } else if changed {
                self.ci_seen.insert(format!("pipeline:{id}"), fp);
                let mine = |_: Kind, _: i64| false;
                out.extend(from_pipeline(
                    &event_context(&self.config, &t, &mine),
                    p,
                    None,
                ));
            }
        }
        for (&id, &p) in self.active.iter() {
            if p == project_id && !todo.contains_key(&id) {
                todo.insert(id, Value::Null);
            }
        }
        for (id, listed) in todo {
            let jobs = match self
                .client
                .pager(ep::pipeline_jobs(project_id, id).query("include_retried", "false"))
                .all()
                .await
            {
                Ok(j) => j,
                Err(e) => return Err(format!("{}: jobs of #{id}: {e}", t.path)),
            };
            let pipeline = if listed.is_null() {
                match self.client.send(&ep::pipeline(project_id, id)).await {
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
            let c = event_context(&self.config, &t, &mine);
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
            if self.config.write
                && let Some(db) = self.dbs.get(project_id).await
            {
                let (pipeline, jobs) = (pipeline.clone(), jobs.clone());
                let res = db
                    .transact(move |c| {
                        let mut users = Vec::new();
                        mirror::collect_users(&pipeline, &mut users);
                        mirror::upsert_users(c, &users)?;
                        mirror::upsert_pipeline(c, &pipeline, false)?;
                        mirror::replace_jobs(c, id, "build", &jobs)?;
                        Ok(())
                    })
                    .await;
                if res.is_ok() {
                    self.dirty.insert(project_id);
                }
            }
        }
        Ok(())
    }

    async fn deployments(
        &mut self,
        target: &Target,
        out: &mut Vec<FollowEvent>,
    ) -> Result<(), String> {
        let after = self.cutoff.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        let list = match self
            .client
            .send(&ep::deployments(target.id, Some(&after)).query("per_page", 50))
            .await
        {
            Ok(r) => r.body,
            Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(403 | 404)) => return Ok(()),
            Err(e) => return Err(format!("{}: deployments: {e}", target.path)),
        };
        let mine = |_: Kind, _: i64| false;
        let c = event_context(&self.config, target, &mine);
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

    async fn refresh_item(&mut self, project_id: u64, kind: Kind, iid: i64) {
        let Some(db) = self.dbs.get(project_id).await else {
            return;
        };
        let dk = match kind {
            Kind::Mr => doc::Kind::Mr,
            Kind::Issue => doc::Kind::Issue,
            _ => return,
        };
        let Ok(f) = crate::actions::fetch_item(&self.client, project_id, dk, iid).await else {
            return;
        };
        let me = self.config.me.clone();
        let res = db
            .run(move |s| {
                crate::actions::store_item(s.connection(), &f)?;
                Ok(me.map(|m| mine_index(s, &m)).unwrap_or_default())
            })
            .await;
        if let Ok(mine) = res {
            self.mine.retain(|(p, _, _)| *p != project_id);
            self.mine
                .extend(mine.into_iter().map(|(k, i)| (project_id, k, i)));
            self.dirty.insert(project_id);
        }
    }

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
            let build = self.config.build;
            let _ = db
                .run(move |s| {
                    crate::files::materialize(&root, s, crate::workspace::Kind::Project, build)
                        .map_err(|e| crate::sync::SyncError::Other(e.to_string()))
                })
                .await;
        }
        self.last_materialize = Some(Instant::now());
    }

    async fn act(&mut self, action: ActionRequest) -> (bool, String) {
        use crate::api::endpoints::write as w;
        let (pid, desc, request) = match &action {
            ActionRequest::RetryJob(p, id) => {
                (*p, format!("retry job #{id}"), a::job_retry(*p, *id))
            }
            ActionRequest::CancelJob(p, id) => {
                (*p, format!("cancel job #{id}"), a::job_cancel(*p, *id))
            }
            ActionRequest::RetryPipeline(p, id) => (
                *p,
                format!("retry pipeline #{id}"),
                a::pipeline_retry(*p, *id),
            ),
            ActionRequest::CancelPipeline(p, id) => (
                *p,
                format!("cancel pipeline #{id}"),
                a::pipeline_cancel(*p, *id),
            ),
            ActionRequest::Approve(p, iid) => {
                (*p, format!("approve !{iid}"), a::approve(*p, *iid, None))
            }
            ActionRequest::Unapprove(p, iid) => {
                (*p, format!("unapprove !{iid}"), a::unapprove(*p, *iid))
            }
            ActionRequest::Merge {
                project_id: pid,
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
            ActionRequest::Comment {
                project_id: pid,
                on,
                iid,
                body,
            } => {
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
            ActionRequest::RunPipeline {
                project_id: pid,
                git_ref,
                variables: vars,
            } => (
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
                    s.connection().execute(
                        "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, 'follow', ?2, ?3, ?4)",
                        rusqlite::params![jiff::Timestamp::now().to_string(), entity, method, res],
                    )?;
                    Ok(())
                })
                .await;
        }
        match action {
            ActionRequest::Approve(p, iid)
            | ActionRequest::Unapprove(p, iid)
            | ActionRequest::Merge {
                project_id: p, iid, ..
            } if ok && self.config.write => {
                self.refresh_item(p, Kind::Mr, iid).await;
            }
            ActionRequest::Comment {
                project_id: pid,
                on,
                iid,
                ..
            } if ok && self.config.write => self.refresh_item(pid, on, iid).await,
            _ => {}
        }
        (ok, message)
    }
}

// Each open database holds 3 descriptors, and macOS allows 256 per process (ADR-0021).
const MAX_OPEN_DBS: usize = 16;

struct Dbs {
    roots: HashMap<u64, PathBuf>,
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

    async fn get(&mut self, project_id: u64) -> Option<Db> {
        if let Some(i) = self.open.iter().position(|(p, _)| *p == project_id) {
            let e = self.open.remove(i)?;
            let db = e.1.clone();
            self.open.push_back(e);
            return Some(db);
        }
        let path = Self::path(self.roots.get(&project_id)?);
        let store = tokio::task::spawn_blocking(move || crate::store::Store::open(&path))
            .await
            .ok()?
            .ok()?;
        if self.open.len() >= MAX_OPEN_DBS {
            self.open.pop_front();
        }
        let db = Db::new(store);
        self.open.push_back((project_id, db.clone()));
        Some(db)
    }
}

async fn next_command(commands: &mut Option<mpsc::Receiver<Command>>) -> Command {
    loop {
        match commands {
            Some(rx) => match rx.recv().await {
                Some(c) => return c,
                None => *commands = None,
            },
            None => std::future::pending().await,
        }
    }
}

/// Deadline of one job-log fetch (status and trace, retries included), PLAN-0023.
pub const LOG_FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const LOG_EVERY: Duration = Duration::from_secs(3);

// Watchers live outside the engine so commands reach them during a poll (ADR-0021).
struct Watchers {
    client: Client,
    messages: mpsc::Sender<Message>,
    tasks: HashMap<i64, JoinHandle<()>>,
}

impl Watchers {
    fn new(client: Client, messages: mpsc::Sender<Message>) -> Self {
        Self {
            client,
            messages,
            tasks: HashMap::new(),
        }
    }

    fn watch(&mut self, project_id: u64, job_id: i64) {
        if self.tasks.get(&job_id).is_some_and(|h| !h.is_finished()) {
            tracing::debug!("job {job_id}: already watched");
            return;
        }
        tracing::debug!("job {job_id}: watching the log (project {project_id})");
        let handle = tokio::spawn(watch_log(
            self.client.clone(),
            project_id,
            job_id,
            self.messages.clone(),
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

#[derive(Debug, PartialEq, Eq)]
struct LogFailure {
    error: String,
    retry: bool,
}

fn permanent(error: &crate::api::ApiError) -> bool {
    matches!(error.status().map(|s| s.as_u16()), Some(401 | 403 | 404))
}

async fn watch_log(
    client: Client,
    project_id: u64,
    job_id: i64,
    messages: mpsc::Sender<Message>,
    deadline: Duration,
    every: Duration,
) {
    let mut last_len = usize::MAX;
    let mut last_status = String::new();
    loop {
        match fetch_log(&client, project_id, job_id, deadline).await {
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
                    if messages.send(Message::Log(chunk)).await.is_err() || done {
                        return;
                    }
                }
            }
            Err(f) => {
                let next = if f.retry { "retrying" } else { "giving up" };
                tracing::debug!("job {job_id}: {}; {next}", f.error);
                let msg = Message::LogError {
                    job_id,
                    error: f.error,
                    retrying: f.retry,
                };
                if messages.send(msg).await.is_err() || !f.retry {
                    return;
                }
            }
        }
        tokio::time::sleep(every).await;
    }
}

async fn fetch_log(
    client: &Client,
    project_id: u64,
    job_id: i64,
    deadline: Duration,
) -> Result<(String, String), LogFailure> {
    let started = Instant::now();
    let late = |what: &str| LogFailure {
        error: format!("{what}: no answer within {}s", deadline.as_secs_f32()),
        retry: true,
    };
    let status =
        match tokio::time::timeout(deadline, client.send(&a::job(project_id, job_id))).await {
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
    let text = match tokio::time::timeout(left, client.get_text(&a::job_trace(project_id, job_id)))
        .await
    {
        Err(_) => return Err(late("job log")),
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

    async fn job(server: &MockServer, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(JOB))
            .respond_with(response)
            .with_priority(1)
            .mount(server)
            .await;
    }

    async fn trace(server: &MockServer, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(TRACE))
            .respond_with(response)
            .with_priority(1)
            .mount(server)
            .await;
    }

    async fn first(server: &MockServer, deadline: Duration) -> Message {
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
        assert_eq!(engine.dbs.open.back().map(|(p, _)| *p), Some(40));
        assert!(engine.dbs.get(40).await.is_some());
        assert_eq!(engine.dbs.open.len(), MAX_OPEN_DBS);
        assert!(engine.dbs.get(999).await.is_none(), "no workspace, no DB");
    }

    #[tokio::test]
    async fn quiet_start_does_not_pull_old_feed_events_later() {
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
                Ok(Some(Message::Status(_))) => ticks += 1,
                Ok(Some(Message::Events(evs))) => {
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
            Message::Log(c) => {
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
            Some(Message::LogError {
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
            Message::LogError {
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
            Message::Log(c) => assert_eq!((c.text.as_str(), c.finished), ("", false)),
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
            Message::LogError {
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
        assert!(
            matches!(m, Message::Log(_)),
            "the log comes first, got {m:?}"
        );
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
        run.abort();
    }
}
