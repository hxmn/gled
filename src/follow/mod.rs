//! `gled follow`: live activity of a project, group or instance (ADR-0016, PLAN-0015).
//!
//! The engine polls GitLab and turns what it sees into [`FollowEvent`]s. They are shown in the
//! TUI, or streamed as lines/NDJSON without a terminal.

pub mod engine;
pub mod joblog;
pub mod plain;
pub mod tui;
pub mod websocket;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What an event is about. The order is the chip order (keys 1–8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Mr,
    Issue,
    Comment,
    Pipeline,
    Job,
    Push,
    Deploy,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Mr,
        Kind::Issue,
        Kind::Comment,
        Kind::Pipeline,
        Kind::Job,
        Kind::Push,
        Kind::Deploy,
        Kind::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Mr => "mr",
            Kind::Issue => "issue",
            Kind::Comment => "comment",
            Kind::Pipeline => "pipeline",
            Kind::Job => "job",
            Kind::Push => "push",
            Kind::Deploy => "deploy",
            Kind::Other => "other",
        }
    }

    /// Label on the filter chip.
    pub fn title(self) -> &'static str {
        match self {
            Kind::Mr => "MR",
            Kind::Issue => "Issue",
            Kind::Comment => "Comment",
            Kind::Pipeline => "Pipeline",
            Kind::Job => "Job",
            Kind::Push => "Push",
            Kind::Deploy => "Deploy",
            Kind::Other => "Other",
        }
    }

    pub fn parse(text: &str) -> Option<Kind> {
        let s = text.trim().to_lowercase();
        let s = s.strip_suffix('s').unwrap_or(&s);
        Kind::ALL
            .into_iter()
            .find(|k| k.name() == s || (s == "merge_request" && *k == Kind::Mr))
    }
}

/// Parse a comma list of kinds (`mr,issue,job`).
pub fn parse_kinds(text: &str) -> Result<BTreeSet<Kind>, String> {
    let mut out = BTreeSet::new();
    for part in text.split(',').filter(|p| !p.trim().is_empty()) {
        out.insert(Kind::parse(part).ok_or_else(|| {
            format!(
                "unknown event kind {part:?}; known: {}",
                Kind::ALL.map(Kind::name).join(", ")
            )
        })?);
    }
    Ok(out)
}

/// Outcome/status of the event, for colouring and glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Ok,
    Failed,
    Running,
    Pending,
    Canceled,
    Info,
}

impl State {
    pub fn from_ci(status: &str) -> State {
        match status {
            "success" | "passed" => State::Ok,
            "failed" => State::Failed,
            "running" => State::Running,
            "canceled" | "canceling" | "skipped" => State::Canceled,
            "created"
            | "pending"
            | "waiting_for_resource"
            | "preparing"
            | "scheduled"
            | "manual" => State::Pending,
            _ => State::Info,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Failed => "failed",
            State::Running => "running",
            State::Pending => "pending",
            State::Canceled => "canceled",
            State::Info => "",
        }
    }

    /// Whether a CI object in this state can still change.
    pub fn active(self) -> bool {
        matches!(self, State::Running | State::Pending)
    }
}

/// One row of the activity stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FollowEvent {
    /// Stable identity: `ev:<id>`, `pipeline:<id>`, `job:<id>`, `deploy:<id>`. CI rows with the
    /// same key replace each other (updated in place).
    pub key: String,
    /// RFC 3339 time of the event (for CI rows: the last transition).
    pub at: String,
    pub kind: Kind,
    /// What happened: `opened`, `merged`, `commented`, `pushed`, `running`, `failed`, …
    pub action: String,
    pub state: State,
    pub project: String,
    pub project_id: u64,
    /// `!44`, `#77`, `#812` (pipeline), `#9123` (job).
    pub reference: String,
    pub summary: String,
    pub actor: Option<String>,
    pub url: Option<String>,
    #[serde(rename = "ref", skip_serializing_if = "Option::is_none")]
    pub git_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iid: Option<i64>,
    /// For comments: what the comment is on (`mr` or `issue`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<Kind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pipeline_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<i64>,
    /// Involves the token user (authored, assigned, review requested, mentioned, triggered).
    pub involves_me: bool,
}

/// Which events to show.
#[derive(Debug, Clone)]
pub struct Filters {
    pub kinds: BTreeSet<Kind>,
    pub mine: bool,
    pub search: String,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            kinds: Kind::ALL.into_iter().collect(),
            mine: false,
            search: String::new(),
        }
    }
}

impl Filters {
    pub fn accepts(&self, event: &FollowEvent) -> bool {
        if !self.kinds.contains(&event.kind) || (self.mine && !event.involves_me) {
            return false;
        }
        if self.search.is_empty() {
            return true;
        }
        let q = self.search.to_lowercase();
        [
            event.summary.as_str(),
            event.project.as_str(),
            event.reference.as_str(),
            event.action.as_str(),
            event.actor.as_deref().unwrap_or(""),
            event.git_ref.as_deref().unwrap_or(""),
        ]
        .iter()
        .any(|f| f.to_lowercase().contains(&q))
    }
}

fn text_at(value: &Value, pointer: &str) -> Option<String> {
    value
        .pointer(pointer)
        .and_then(Value::as_str)
        .map(str::to_string)
}
fn int_at(value: &Value, pointer: &str) -> Option<i64> {
    value.pointer(pointer).and_then(Value::as_i64)
}

/// First line of `text`, at most `max` characters.
pub fn excerpt(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() > max {
        format!(
            "{}…",
            line.chars().take(max.saturating_sub(1)).collect::<String>()
        )
    } else {
        line.to_string()
    }
}

/// `133.4` seconds -> `2m13s`.
pub fn duration(secs: f64) -> String {
    let t = secs.max(0.0).round() as u64;
    match t {
        0..=59 => format!("{t}s"),
        60..=3599 => format!("{}m{:02}s", t / 60, t % 60),
        _ => format!("{}h{:02}m", t / 3600, (t % 3600) / 60),
    }
}

/// Context for normalizing API objects.
pub struct EventContext<'a> {
    pub project: &'a str,
    pub project_id: u64,
    /// GitLab web URL without a trailing slash.
    pub web: &'a str,
    pub me: Option<&'a str>,
    /// Whether the token user is involved in MR/issue `(kind, iid)` (author/assignee/reviewer).
    pub mine: &'a (dyn Fn(Kind, i64) -> bool + Sync),
}

impl EventContext<'_> {
    fn is_me(&self, user: Option<&str>) -> bool {
        matches!((self.me, user), (Some(m), Some(u)) if m == u)
    }
    fn item_url(&self, kind: Kind, iid: i64) -> String {
        let seg = if kind == Kind::Mr {
            "merge_requests"
        } else {
            "issues"
        };
        format!("{}/{}/-/{seg}/{iid}", self.web, self.project)
    }
}

/// A `GET …/events` object as a stream event (`None` for events gled does not show).
pub fn from_event(cx: &EventContext<'_>, event: &Value) -> Option<FollowEvent> {
    let id = int_at(event, "/id")?;
    let at = text_at(event, "/created_at")?;
    let actor = text_at(event, "/author/username").or_else(|| text_at(event, "/author_username"));
    let action_name = text_at(event, "/action_name").unwrap_or_default();
    let target_type = text_at(event, "/target_type").unwrap_or_default();
    let title = text_at(event, "/target_title").unwrap_or_default();
    let by_me = cx.is_me(actor.as_deref());
    let who = actor.clone().unwrap_or_else(|| "someone".into());
    let mut e = FollowEvent {
        key: format!("ev:{id}"),
        at,
        kind: Kind::Other,
        action: action_name.clone(),
        state: State::Info,
        project: cx.project.to_string(),
        project_id: cx.project_id,
        reference: String::new(),
        summary: String::new(),
        actor,
        url: None,
        git_ref: None,
        iid: None,
        on: None,
        pipeline_id: None,
        job_id: None,
        involves_me: by_me,
    };
    if let Some(push) = event.get("push_data").filter(|p| p.is_object()) {
        let r = text_at(push, "/ref").unwrap_or_default();
        let n = int_at(push, "/commit_count").unwrap_or(0);
        let ref_type = text_at(push, "/ref_type").unwrap_or_else(|| "branch".into());
        e.kind = Kind::Push;
        e.git_ref = Some(r.clone());
        e.summary = match (action_name.as_str(), text_at(push, "/action").as_deref()) {
            ("deleted", _) | (_, Some("removed")) => format!("{who} deleted {ref_type} {r}"),
            ("pushed new", _) | (_, Some("created")) => {
                format!(
                    "{who} pushed new {ref_type} {r}: {}",
                    excerpt(&text_at(push, "/commit_title").unwrap_or_default(), 60)
                )
            }
            _ => format!(
                "{who} pushed {n} commit{} to {r}: {}",
                if n == 1 { "" } else { "s" },
                excerpt(&text_at(push, "/commit_title").unwrap_or_default(), 60)
            ),
        };
        e.action = "pushed".into();
        e.url = Some(format!("{}/{}/-/commits/{r}", cx.web, cx.project));
        return Some(e);
    }
    match target_type.as_str() {
        "MergeRequest" | "Issue" => {
            let kind = if target_type == "MergeRequest" {
                Kind::Mr
            } else {
                Kind::Issue
            };
            let iid = int_at(event, "/target_iid")?;
            let sigil = if kind == Kind::Mr { "!" } else { "#" };
            let (action, state) = match action_name.as_str() {
                "accepted" => ("merged", State::Ok),
                "closed" => ("closed", State::Canceled),
                "approved" => ("approved", State::Ok),
                "reopened" => ("reopened", State::Info),
                "opened" | "created" => ("opened", State::Info),
                other => (other, State::Info),
            };
            e.kind = kind;
            e.action = action.into();
            e.state = state;
            e.iid = Some(iid);
            e.reference = format!("{sigil}{iid}");
            e.summary = format!("{sigil}{iid} {action} by {who}: {}", excerpt(&title, 70));
            e.url = Some(cx.item_url(kind, iid));
            e.involves_me = by_me || (cx.mine)(kind, iid);
        }
        "Note" | "DiscussionNote" | "DiffNote" => {
            let on = match text_at(event, "/note/noteable_type").as_deref() {
                Some("MergeRequest") => Kind::Mr,
                Some("Issue") => Kind::Issue,
                _ => return None,
            };
            let iid = int_at(event, "/note/noteable_iid")?;
            let body = text_at(event, "/note/body").unwrap_or_default();
            let sigil = if on == Kind::Mr { "!" } else { "#" };
            let note_id = int_at(event, "/note/id").unwrap_or(0);
            e.kind = Kind::Comment;
            e.action = "commented".into();
            e.on = Some(on);
            e.iid = Some(iid);
            e.reference = format!("{sigil}{iid}");
            e.summary = format!("{sigil}{iid} {who}: {}", excerpt(&body, 80));
            e.url = Some(format!("{}#note_{note_id}", cx.item_url(on, iid)));
            let mentioned = cx.me.is_some_and(|m| body.contains(&format!("@{m}")));
            e.involves_me = by_me || mentioned || (cx.mine)(on, iid);
        }
        "WikiPage::Meta" => {
            e.summary = format!("{who} {action_name} wiki page {}", excerpt(&title, 60));
            e.action = format!("wiki {action_name}");
        }
        "Milestone" => {
            e.summary = format!("{who} {action_name} milestone {title}");
        }
        "Project" | "" => {
            e.summary = format!("{who} {action_name} {}", cx.project);
        }
        other => {
            e.summary = format!(
                "{who} {action_name} {} {}",
                other.to_lowercase(),
                excerpt(&title, 60)
            );
        }
    }
    Some(e)
}

/// A pipeline as a (live, updated-in-place) stream row. `jobs` = (finished, total) if known.
pub fn from_pipeline(
    cx: &EventContext<'_>,
    pipeline: &Value,
    jobs: Option<(usize, usize)>,
) -> Option<FollowEvent> {
    let id = int_at(pipeline, "/id")?;
    let status = text_at(pipeline, "/status").unwrap_or_default();
    let state = State::from_ci(&status);
    let r = text_at(pipeline, "/ref").unwrap_or_default();
    let actor = text_at(pipeline, "/user/username");
    let mut summary = format!("#{id} {status} · {r}");
    if let Some((done, total)) = jobs {
        summary.push_str(&format!(" · {done}/{total} jobs"));
    }
    if let Some(d) = pipeline
        .get("duration")
        .and_then(Value::as_f64)
        .filter(|_| !state.active())
    {
        summary.push_str(&format!(" · {}", duration(d)));
    }
    Some(FollowEvent {
        key: format!("pipeline:{id}"),
        at: text_at(pipeline, "/updated_at").or_else(|| text_at(pipeline, "/created_at"))?,
        kind: Kind::Pipeline,
        action: status,
        state,
        project: cx.project.to_string(),
        project_id: cx.project_id,
        reference: format!("#{id}"),
        summary,
        involves_me: cx.is_me(actor.as_deref()),
        actor,
        url: text_at(pipeline, "/web_url"),
        git_ref: Some(r),
        iid: None,
        on: None,
        pipeline_id: Some(id),
        job_id: None,
    })
}

/// A job as a (live, updated-in-place) stream row.
pub fn from_job(cx: &EventContext<'_>, job: &Value) -> Option<FollowEvent> {
    let id = int_at(job, "/id")?;
    let status = text_at(job, "/status").unwrap_or_default();
    let state = State::from_ci(&status);
    let name = text_at(job, "/name").unwrap_or_default();
    let r = text_at(job, "/ref").unwrap_or_default();
    let actor = text_at(job, "/user/username");
    let at = text_at(job, "/finished_at")
        .or_else(|| text_at(job, "/started_at"))
        .or_else(|| text_at(job, "/created_at"))?;
    let mut summary = format!("{name} #{id} {status} · {r}");
    match job.get("duration").and_then(Value::as_f64) {
        Some(d) => summary.push_str(&format!(" · {}", duration(d))),
        None if state == State::Running => {
            if let Some(started) =
                text_at(job, "/started_at").and_then(|t| t.parse::<jiff::Timestamp>().ok())
            {
                let secs = (jiff::Timestamp::now() - started).get_seconds() as f64;
                summary.push_str(&format!(" · {}", duration(secs)));
            }
        }
        None => {}
    }
    if state == State::Failed
        && let Some(reason) = text_at(job, "/failure_reason").filter(|r| r != "script_failure")
    {
        summary.push_str(&format!(" ({})", reason.replace('_', " ")));
    }
    Some(FollowEvent {
        key: format!("job:{id}"),
        at,
        kind: Kind::Job,
        action: status,
        state,
        project: cx.project.to_string(),
        project_id: cx.project_id,
        reference: format!("#{id}"),
        summary,
        involves_me: cx.is_me(actor.as_deref()),
        actor,
        url: text_at(job, "/web_url"),
        git_ref: Some(r),
        iid: None,
        on: None,
        pipeline_id: int_at(job, "/pipeline/id"),
        job_id: Some(id),
    })
}

/// A deployment as a stream row.
pub fn from_deployment(cx: &EventContext<'_>, deployment: &Value) -> Option<FollowEvent> {
    let id = int_at(deployment, "/id")?;
    let status = text_at(deployment, "/status").unwrap_or_default();
    let env = text_at(deployment, "/environment/name").unwrap_or_else(|| "?".into());
    let r = text_at(deployment, "/ref").unwrap_or_default();
    let actor = text_at(deployment, "/user/username");
    Some(FollowEvent {
        key: format!("deploy:{id}"),
        at: text_at(deployment, "/updated_at").or_else(|| text_at(deployment, "/created_at"))?,
        kind: Kind::Deploy,
        action: status.clone(),
        state: State::from_ci(&status),
        project: cx.project.to_string(),
        project_id: cx.project_id,
        reference: format!("deploy {}", int_at(deployment, "/iid").unwrap_or(id)),
        summary: format!("{env}: {status} · {r}"),
        involves_me: cx.is_me(actor.as_deref()),
        actor,
        url: text_at(deployment, "/environment/external_url"),
        git_ref: Some(r),
        iid: None,
        on: None,
        pipeline_id: None,
        job_id: int_at(deployment, "/deployable/id"),
    })
}

/// `2026-10-22T14:02:29.123Z` -> local `14:02:29`.
pub fn local_time(timestamp: &str) -> String {
    timestamp
        .parse::<jiff::Timestamp>()
        .map(|t| {
            t.to_zoned(jiff::tz::TimeZone::system())
                .strftime("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| timestamp.chars().take(19).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str) -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/gitlab/web")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }

    fn event_context<'a>(mine: &'a (dyn Fn(Kind, i64) -> bool + Sync)) -> EventContext<'a> {
        EventContext {
            project: "gled-e2e/web",
            project_id: 1,
            web: "https://gitlab.example.com",
            me: Some("root"),
            mine,
        }
    }

    #[test]
    fn normalizes_every_captured_event() {
        let no = |_: Kind, _: i64| false;
        let c = event_context(&no);
        let events = fixture("events_all.json");
        let out: Vec<FollowEvent> = events
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| from_event(&c, e))
            .collect();
        assert_eq!(
            out.len(),
            events.as_array().unwrap().len(),
            "every captured event maps to a row"
        );
        let kinds: BTreeSet<Kind> = out.iter().map(|e| e.kind).collect();
        assert!(
            kinds.contains(&Kind::Mr)
                && kinds.contains(&Kind::Issue)
                && kinds.contains(&Kind::Comment)
                && kinds.contains(&Kind::Push)
        );
        let merged = out.iter().find(|e| e.action == "merged").unwrap();
        assert_eq!(merged.state, State::Ok);
        assert!(
            merged
                .summary
                .starts_with(&format!("{} merged by root: ", merged.reference))
        );
        assert!(
            merged
                .url
                .as_deref()
                .unwrap()
                .contains("/-/merge_requests/")
        );
        let comment = out
            .iter()
            .find(|e| e.kind == Kind::Comment && e.on == Some(Kind::Mr))
            .unwrap();
        assert!(comment.url.as_deref().unwrap().contains("#note_"));
        assert!(comment.involves_me, "authored by me");
        let push = out.iter().find(|e| e.kind == Kind::Push).unwrap();
        assert!(push.summary.starts_with("root pushed"), "{}", push.summary);
    }

    #[test]
    fn mentions_and_items_involve_me() {
        let mine = |k: Kind, iid: i64| k == Kind::Issue && iid == 3;
        let c = EventContext {
            me: Some("alice"),
            ..event_context(&mine)
        };
        let note = json!({"id": 1, "created_at": "2026-10-22T00:00:00Z", "action_name": "commented on", "target_type": "Note",
            "author": {"username": "bob"}, "note": {"id": 9, "body": "hey @alice look", "noteable_type": "MergeRequest", "noteable_iid": 5}});
        assert!(from_event(&c, &note).unwrap().involves_me);
        let issue = json!({"id": 2, "created_at": "2026-10-22T00:00:00Z", "action_name": "closed", "target_type": "Issue",
            "target_iid": 3, "target_title": "x", "author": {"username": "bob"}});
        let e = from_event(&c, &issue).unwrap();
        assert!(e.involves_me);
        assert_eq!(e.state, State::Canceled);
    }

    #[test]
    fn pipelines_and_jobs_become_events() {
        let no = |_: Kind, _: i64| false;
        let c = event_context(&no);
        let p = &fixture("pipeline_6.json");
        let e = from_pipeline(&c, p, Some((1, 2))).unwrap();
        assert_eq!(e.key, format!("pipeline:{}", p["id"]));
        assert!(e.summary.contains("1/2 jobs"));
        let j = json!({"id": 9123, "name": "test:unit", "status": "failed", "ref": "main", "duration": 133.4,
            "failure_reason": "script_failure", "finished_at": "2026-10-22T14:02:29Z", "pipeline": {"id": 812}, "user": {"username": "root"}});
        let e = from_job(&c, &j).unwrap();
        assert_eq!(e.summary, "test:unit #9123 failed · main · 2m13s");
        assert_eq!(e.state, State::Failed);
        assert_eq!(e.pipeline_id, Some(812));
        assert!(e.involves_me);
    }

    #[test]
    fn filters_accept_by_kind_and_search() {
        assert_eq!(parse_kinds("mr, issues,Job").unwrap().len(), 3);
        assert!(parse_kinds("bogus").is_err());
        let no = |_: Kind, _: i64| false;
        let c = event_context(&no);
        let ev = from_event(&c, &fixture("events_all.json")[0]).unwrap();
        let mut f = Filters::default();
        assert!(f.accepts(&ev));
        f.kinds.remove(&ev.kind);
        assert!(!f.accepts(&ev));
        let mut f = Filters {
            search: "ROOT".into(),
            ..Default::default()
        };
        assert!(f.accepts(&ev));
        f.search = "nomatch-xyz".into();
        assert!(!f.accepts(&ev));
        assert_eq!(duration(3725.0), "1h02m");
    }
}
