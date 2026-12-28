//! TUI state and key handling (TEA style: `on_key`/`on_msg` change state, `ui::draw` renders it).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use serde_json::Value;

use super::labels::{Labels, is_label_key};
use super::theme::Theme;
use crate::follow::engine::{ActionRequest, Command, LogChunk, Message, Status};
use crate::follow::joblog::{self, Log};
use crate::follow::{Filters, FollowEvent, Kind, State, excerpt};

/// Rows kept in memory; older ones are dropped (and their labels recycled).
pub const MAX_ROWS: usize = 5000;
const TOAST_FOR: Duration = Duration::from_secs(4);
/// Debug lines kept for the debug pane.
pub const MAX_DEBUG_LINES: usize = 1000;

/// Static facts about the session, from the CLI.
#[derive(Debug, Clone)]
pub struct Setup {
    /// `gled-e2e/web`, `acme (group, 12 projects)`, …
    pub title: String,
    pub host: String,
    pub interval: Duration,
    pub project_scope: bool,
    /// Stripped from project paths in a group root (`acme/` in `acme/web`).
    pub prefix: Option<String>,
    /// Workspace roots by project id (details popups read their DBs).
    pub roots: HashMap<u64, PathBuf>,
    pub default_branches: HashMap<u64, String>,
    pub theme: Theme,
    pub bell: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Stream,
    Log,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    /// Typing a stream search (applied while typing).
    Search,
    /// `␣` pressed; the typed part of a label.
    Jump(String),
    /// Typing a log search.
    LogSearch,
}

/// Side effects the event loop performs (terminal writes, processes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    Bell,
    Copy(String),
    Open(String),
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub ok: bool,
    pub at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Popup {
    Help,
    Confirm {
        title: String,
        body: Vec<String>,
        action: ActionRequest,
        danger: bool,
    },
    Merge {
        project_id: u64,
        iid: i64,
        title: String,
        target: String,
        sha: String,
        squash: bool,
        remove_branch: bool,
    },
    Comment {
        project_id: u64,
        on: Kind,
        iid: i64,
        title: String,
        input: String,
    },
    Run {
        project_id: u64,
        git_ref: String,
        variables: String,
        field: usize,
    },
    Jobs {
        title: String,
        keys: Vec<String>,
        selected: usize,
    },
    Details {
        title: String,
        lines: Vec<String>,
        url: Option<String>,
        scroll: usize,
    },
}

/// An open job log.
#[derive(Debug, Clone)]
pub struct Tab {
    pub job_id: i64,
    pub project_id: u64,
    pub name: String,
    pub status: String,
    pub url: Option<String>,
    pub log: Log,
    pub folded: Vec<bool>,
    /// Visible line indices.
    pub rows: Vec<usize>,
    /// Index into `rows`.
    pub cursor: usize,
    pub offset: usize,
    pub follow: bool,
    pub loaded: bool,
    pub finished: bool,
    /// The last fetch failed: the message, and whether the watcher keeps trying.
    pub error: Option<(String, bool)>,
    bytes: usize,
}

impl Tab {
    fn new(event: &FollowEvent) -> Self {
        Self {
            job_id: event.job_id.unwrap_or_default(),
            project_id: event.project_id,
            name: job_name(event),
            status: event.action.clone(),
            url: event.url.clone(),
            log: Log::default(),
            folded: Vec::new(),
            rows: Vec::new(),
            cursor: 0,
            offset: 0,
            follow: true,
            loaded: false,
            finished: false,
            error: None,
            bytes: 0,
        }
    }

    pub fn state(&self) -> State {
        State::from_ci(&self.status)
    }

    pub fn apply(&mut self, chunk: &LogChunk) {
        self.error = None;
        self.status = chunk.status.clone();
        self.finished = chunk.finished;
        let first = !self.loaded;
        self.loaded = true;
        if chunk.text.len() == self.bytes && !first {
            return;
        }
        self.bytes = chunk.text.len();
        let log = joblog::parse(&chunk.text);
        let mut folded = log.default_folds(self.state() == State::Failed);
        for (i, f) in self.folded.iter().enumerate().take(folded.len()) {
            folded[i] = *f;
        }
        self.log = log;
        self.folded = folded;
        self.refresh();
        if self.follow {
            self.cursor = self.rows.len().saturating_sub(1);
        }
    }

    fn refresh(&mut self) {
        let line = self.rows.get(self.cursor).copied();
        self.rows = self.log.visible(&self.folded);
        if let Some(l) = line {
            self.cursor = self
                .rows
                .iter()
                .position(|&r| r >= l)
                .unwrap_or(self.rows.len().saturating_sub(1));
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
    }

    fn move_by(&mut self, delta: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;
        self.cursor = (self.cursor as isize + delta).clamp(0, last.max(0)) as usize;
        self.follow = self.cursor as isize == last && delta > 0 && self.follow;
    }

    fn end(&mut self) {
        self.cursor = self.rows.len().saturating_sub(1);
        self.follow = true;
    }

    fn toggle(&mut self) {
        let Some(&line) = self.rows.get(self.cursor) else {
            return;
        };
        let l = &self.log.lines[line];
        let Some(s) = l.section else { return };
        if l.header {
            self.folded[s] = !self.folded[s];
        } else {
            self.folded[s] = true;
            let header = self.log.sections[s].header;
            self.refresh();
            self.cursor = self.rows.iter().position(|&r| r == header).unwrap_or(0);
            self.follow = false;
            return;
        }
        self.refresh();
        self.follow = false;
    }

    fn set_all(&mut self, folded: bool) {
        self.folded.iter_mut().for_each(|f| *f = folded);
        self.refresh();
    }

    fn find(&mut self, query: &str, forward: bool) -> bool {
        let n = self.log.lines.len();
        if query.is_empty() || n == 0 {
            return false;
        }
        let q = query.to_lowercase();
        let cur = self.rows.get(self.cursor).copied().unwrap_or(0);
        for step in 1..=n {
            let i = if forward {
                (cur + step) % n
            } else {
                (cur + n - step % n) % n
            };
            let l = &self.log.lines[i];
            if !l.plain.to_lowercase().contains(&q) {
                continue;
            }
            let mut s = if l.header {
                l.section.and_then(|s| self.log.sections[s].parent)
            } else {
                l.section
            };
            while let Some(x) = s {
                self.folded[x] = false;
                s = self.log.sections[x].parent;
            }
            self.rows = self.log.visible(&self.folded);
            self.cursor = self.rows.iter().position(|&r| r == i).unwrap_or(0);
            self.follow = false;
            return true;
        }
        false
    }
}

/// `build` from `build #31 success · main · 1s`.
pub fn job_name(event: &FollowEvent) -> String {
    event
        .summary
        .split(" #")
        .next()
        .unwrap_or(&event.summary)
        .to_string()
}

pub struct App {
    pub setup: Setup,
    /// Oldest first.
    pub rows: VecDeque<FollowEvent>,
    pub filters: Filters,
    pub mode: Mode,
    pub log_query: String,
    /// Index into the filtered view (0 = newest).
    pub selected: usize,
    selected_key: Option<String>,
    pub offset: usize,
    pub live: bool,
    pub unseen: usize,
    pub paused: bool,
    pub held: Vec<FollowEvent>,
    pub labels: Labels,
    pub tabs: Vec<Tab>,
    pub tab: usize,
    pub show_log: bool,
    pub show_timestamps: bool,
    pub focus: Focus,
    pub zoom: bool,
    /// Share of the body height for the stream, in percent.
    pub split: u16,
    pub popup: Option<Popup>,
    pub help_scroll: usize,
    pub status: Status,
    started: bool,
    pub failures: usize,
    failed_keys: HashSet<String>,
    pub bell: bool,
    pub relative_time: bool,
    pub toast: Option<Toast>,
    pub outbox: Vec<Command>,
    pub effects: Vec<Effect>,
    pub quit: bool,
    /// Stream and log heights from the last draw (for paging).
    pub stream_height: usize,
    pub log_height: usize,
    /// Fixed clock and zone for tests (`None`: the real clock).
    pub now: Option<jiff::Timestamp>,
    pub time_zone: jiff::tz::TimeZone,
    /// `d`: show the debug pane.
    pub debug: bool,
    /// Captured diagnostics, oldest first (at most [`MAX_DEBUG_LINES`]).
    pub debug_lines: VecDeque<String>,
}

impl App {
    pub fn new(setup: Setup, filters: Filters) -> Self {
        let bell = setup.bell;
        Self {
            setup,
            rows: VecDeque::new(),
            filters,
            mode: Mode::Normal,
            log_query: String::new(),
            selected: 0,
            selected_key: None,
            offset: 0,
            live: true,
            unseen: 0,
            paused: false,
            held: Vec::new(),
            labels: Labels::default(),
            tabs: Vec::new(),
            tab: 0,
            show_log: true,
            show_timestamps: false,
            focus: Focus::Stream,
            zoom: false,
            split: 55,
            popup: None,
            help_scroll: 0,
            status: Status::default(),
            started: false,
            failures: 0,
            failed_keys: HashSet::new(),
            bell,
            relative_time: false,
            toast: None,
            outbox: Vec::new(),
            effects: Vec::new(),
            quit: false,
            stream_height: 20,
            log_height: 10,
            now: None,
            time_zone: jiff::tz::TimeZone::system(),
            debug: false,
            debug_lines: VecDeque::new(),
        }
    }

    /// Add captured diagnostics for the debug pane.
    pub fn push_debug(&mut self, lines: impl IntoIterator<Item = String>) {
        self.debug_lines.extend(lines);
        let extra = self.debug_lines.len().saturating_sub(MAX_DEBUG_LINES);
        self.debug_lines.drain(..extra);
    }

    pub fn theme(&self) -> Theme {
        self.setup.theme
    }

    pub fn now(&self) -> jiff::Timestamp {
        self.now.unwrap_or_else(jiff::Timestamp::now)
    }

    /// `14:02:29` (today), `Dec 04 18:42` (another day), or `3m` ago with relative times.
    pub fn time(&self, at: &str) -> String {
        let Ok(t) = at.parse::<jiff::Timestamp>() else {
            return String::new();
        };
        if self.relative_time {
            let secs = (self.now() - t).get_seconds().max(0);
            return match secs {
                0..60 => format!("{secs}s"),
                60..3600 => format!("{}m", secs / 60),
                3600..86400 => format!("{}h", secs / 3600),
                _ => format!("{}d", secs / 86400),
            };
        }
        let z = t.to_zoned(self.time_zone.clone());
        if z.date() == self.now().to_zoned(self.time_zone.clone()).date() {
            z.strftime("%H:%M:%S").to_string()
        } else {
            z.strftime("%b %d %H:%M").to_string()
        }
    }

    /// The filtered stream, newest first.
    pub fn view(&self) -> Vec<&FollowEvent> {
        self.rows
            .iter()
            .rev()
            .filter(|e| self.filters.accepts(e))
            .collect()
    }

    pub fn selected(&self) -> Option<&FollowEvent> {
        self.view().get(self.selected).copied()
    }

    pub fn current_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.tab)
    }

    /// The project column text (prefix stripped in group roots).
    pub fn project_label<'a>(&self, path: &'a str) -> &'a str {
        match &self.setup.prefix {
            Some(p) => path
                .strip_prefix(p.as_str())
                .and_then(|s| s.strip_prefix('/'))
                .unwrap_or(path),
            None => path,
        }
    }

    pub fn toast(&mut self, text: impl Into<String>, ok: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            ok,
            at: Instant::now(),
        });
    }

    pub fn on_tick(&mut self) {
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.at.elapsed() > TOAST_FOR)
        {
            self.toast = None;
        }
    }

    pub fn on_message(&mut self, received: Message) {
        match received {
            Message::Events(evs) if self.paused => self.held.extend(evs),
            Message::Events(evs) => self.ingest(evs),
            Message::Status(s) => {
                self.started = true;
                self.status = s;
            }
            Message::Warning(w) => self.toast(w, false),
            Message::Log(c) => {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.job_id == c.job_id) {
                    t.apply(&c);
                }
            }
            Message::LogError {
                job_id,
                error,
                retrying,
            } => {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.job_id == job_id) {
                    t.error = Some((error, retrying));
                }
            }
            Message::Action { ok, message } => self.toast(message, ok),
        }
        self.sync();
    }

    fn ingest(&mut self, events: Vec<FollowEvent>) {
        for e in events {
            let visible = self.filters.accepts(&e);
            if let Some(p) = self.rows.iter().position(|r| r.key == e.key) {
                self.rows.remove(p);
            }
            let ci = matches!(e.kind, Kind::Job | Kind::Pipeline);
            if ci {
                self.labels.assign(&e.key);
            }
            if ci
                && e.state == State::Failed
                && self.failed_keys.insert(e.key.clone())
                && self.started
                && visible
            {
                self.failures += 1;
                if self.bell {
                    self.effects.push(Effect::Bell);
                }
            }
            if let Some(t) = e
                .job_id
                .and_then(|j| self.tabs.iter_mut().find(|t| t.job_id == j))
                && e.kind == Kind::Job
            {
                t.status = e.action.clone();
            }
            if visible && !self.live {
                self.unseen += 1;
            }
            // A late event goes to its place in time, not to the top (ADR-0021).
            let at = e.at.parse::<jiff::Timestamp>().ok();
            let pos = match at {
                Some(at) => self.rows.partition_point(|r| {
                    r.at.parse::<jiff::Timestamp>().ok().is_none_or(|t| t <= at)
                }),
                None => self.rows.len(),
            };
            self.rows.insert(pos, e);
        }
        while self.rows.len() > MAX_ROWS {
            if let Some(old) = self.rows.pop_front() {
                self.labels.release(&old.key);
            }
        }
    }

    fn sync(&mut self) {
        let view = self.view_keys();
        if self.live || view.is_empty() {
            self.selected = 0;
            return;
        }
        if let Some(k) = &self.selected_key
            && let Some(i) = view.iter().position(|v| v == k)
        {
            self.selected = i;
            return;
        }
        self.selected = self.selected.min(view.len() - 1);
        self.selected_key = Some(view[self.selected].clone());
    }

    fn view_keys(&self) -> Vec<String> {
        self.view().iter().map(|e| e.key.clone()).collect()
    }

    fn go_live(&mut self) {
        self.live = true;
        self.selected = 0;
        self.offset = 0;
        self.unseen = 0;
        self.selected_key = None;
    }

    fn move_selection(&mut self, delta: isize) {
        let view = self.view_keys();
        if view.is_empty() {
            return;
        }
        let new = (self.selected as isize + delta).clamp(0, view.len() as isize - 1) as usize;
        if new == 0 && delta < 0 {
            self.go_live();
            return;
        }
        self.selected = new;
        if new > 0 {
            self.live = false;
            self.selected_key = Some(view[new].clone());
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit = true;
            return;
        }
        if self.popup.is_some() {
            self.popup_key(key);
        } else {
            match self.mode.clone() {
                Mode::Search => self.search_key(key),
                Mode::Jump(p) => self.jump_key(key, p),
                Mode::LogSearch => self.log_search_key(key),
                Mode::Normal => match self.focus {
                    Focus::Stream => self.stream_key(key),
                    Focus::Log => self.log_key(key),
                },
            }
        }
        if self.tabs.is_empty() && self.focus == Focus::Log {
            self.focus = Focus::Stream;
            self.zoom = false;
        }
        self.sync();
    }

    fn stream_key(&mut self, key: KeyEvent) {
        let page = self.stream_height.max(1) as isize;
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc if !self.filters.search.is_empty() => self.filters.search.clear(),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::PageDown => self.move_selection(page),
            KeyCode::PageUp => self.move_selection(-page),
            KeyCode::Home | KeyCode::Char('g') => self.go_live(),
            KeyCode::End | KeyCode::Char('G') => {
                let n = self.view().len();
                self.move_selection(n as isize);
            }
            KeyCode::Char(c @ '1'..='8') => {
                let kind = Kind::ALL[c as usize - '1' as usize];
                if !self.filters.kinds.remove(&kind) {
                    self.filters.kinds.insert(kind);
                }
            }
            KeyCode::Char('0') => self.filters.kinds = Kind::ALL.into_iter().collect(),
            KeyCode::Char('@') => self.filters.mine = !self.filters.mine,
            KeyCode::Char('/') => self.mode = Mode::Search,
            KeyCode::Char(' ') => self.mode = Mode::Jump(String::new()),
            KeyCode::Enter => {
                if let Some(e) = self.selected().cloned() {
                    self.open(&e);
                }
            }
            KeyCode::Char('o') => self.open_url(self.selected().and_then(|e| e.url.clone())),
            KeyCode::Char('y') => self.copy_url(self.selected().and_then(|e| e.url.clone())),
            KeyCode::Char('r') => self.ci_action(true),
            KeyCode::Char('x') => self.ci_action(false),
            KeyCode::Char('a') => self.approve(true),
            KeyCode::Char('u') => self.approve(false),
            KeyCode::Char('M') => self.merge(),
            KeyCode::Char('c') => self.comment(),
            KeyCode::Char('R') => self.run_pipeline(),
            KeyCode::Char('p') => {
                self.paused = !self.paused;
                if !self.paused {
                    let held = std::mem::take(&mut self.held);
                    self.ingest(held);
                }
            }
            KeyCode::Char('t') => self.relative_time = !self.relative_time,
            KeyCode::Char('d') => self.debug = !self.debug,
            KeyCode::Char('b') => {
                self.bell = !self.bell;
                let state = if self.bell { "on" } else { "off" };
                self.toast(format!("bell {state}"), true);
            }
            KeyCode::Char('L') => {
                if self.tabs.is_empty() {
                    self.toast("no job logs open: ⏎ on a job, or ␣ and its label", false);
                } else {
                    self.show_log = !self.show_log;
                }
            }
            KeyCode::Tab if !self.tabs.is_empty() => {
                self.show_log = true;
                self.focus = Focus::Log;
            }
            KeyCode::Char('?') => self.popup = Some(Popup::Help),
            _ => {}
        }
    }

    fn search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.filters.search.clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => self.mode = Mode::Normal,
            KeyCode::Backspace => {
                self.filters.search.pop();
            }
            KeyCode::Char(c) => self.filters.search.push(c),
            _ => {}
        }
    }

    fn jump_key(&mut self, pressed: KeyEvent, mut prefix: String) {
        self.mode = Mode::Normal;
        let KeyCode::Char(c) = pressed.code else {
            return;
        };
        if !is_label_key(c) {
            return;
        }
        prefix.push(c);
        if prefix.len() < 2 {
            if self.labels.any_with_prefix(&prefix) {
                self.mode = Mode::Jump(prefix);
            } else {
                self.toast(format!("no label starts with {prefix}"), false);
            }
            return;
        }
        let row = self
            .labels
            .lookup(&prefix)
            .and_then(|key| self.rows.iter().find(|r| r.key == key))
            .cloned();
        match row {
            Some(e) => self.open(&e),
            None => self.toast(format!("no row labelled {prefix}"), false),
        }
    }

    fn log_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.log_query.clear();
                self.mode = Mode::Normal;
            }
            KeyCode::Enter => {
                self.mode = Mode::Normal;
                self.find_in_log(true);
            }
            KeyCode::Backspace => {
                self.log_query.pop();
            }
            KeyCode::Char(c) => self.log_query.push(c),
            _ => {}
        }
    }

    fn find_in_log(&mut self, forward: bool) {
        let q = self.log_query.clone();
        let Some(t) = self.tabs.get_mut(self.tab) else {
            return;
        };
        if !t.find(&q, forward) && !q.is_empty() {
            self.toast(format!("not found: {q}"), false);
        }
    }

    fn log_key(&mut self, key: KeyEvent) {
        let page = self.log_height.max(1) as isize;
        let Some(t) = self.tabs.get_mut(self.tab) else {
            self.focus = Focus::Stream;
            return;
        };
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Tab | KeyCode::Esc => {
                self.focus = Focus::Stream;
                self.zoom = false;
            }
            KeyCode::Down | KeyCode::Char('j') => t.move_by(1),
            KeyCode::Up | KeyCode::Char('k') => t.move_by(-1),
            KeyCode::PageDown => t.move_by(page),
            KeyCode::PageUp => t.move_by(-page),
            KeyCode::Home | KeyCode::Char('g') => {
                t.cursor = 0;
                t.follow = false;
            }
            KeyCode::End | KeyCode::Char('G') => t.end(),
            KeyCode::Char('f') => {
                if t.follow {
                    t.follow = false;
                } else {
                    t.end();
                }
            }
            KeyCode::Enter | KeyCode::Char(' ') => t.toggle(),
            KeyCode::Char('e') => t.set_all(false),
            KeyCode::Char('E') => t.set_all(true),
            KeyCode::Char('[') => self.tab = (self.tab + self.tabs.len() - 1) % self.tabs.len(),
            KeyCode::Char(']') => self.tab = (self.tab + 1) % self.tabs.len(),
            KeyCode::Char('x') => self.close_tab(),
            KeyCode::Char('s') => self.show_timestamps = !self.show_timestamps,
            KeyCode::Char('d') => self.debug = !self.debug,
            KeyCode::Char('/') => {
                self.log_query.clear();
                self.mode = Mode::LogSearch;
            }
            KeyCode::Char('n') => self.find_in_log(true),
            KeyCode::Char('N') => self.find_in_log(false),
            KeyCode::Char('z') => self.zoom = !self.zoom,
            KeyCode::Char('+') => self.split = self.split.saturating_sub(10).max(20),
            KeyCode::Char('-') => self.split = (self.split + 10).min(80),
            KeyCode::Char('r') => {
                let (pid, id, name) = (t.project_id, t.job_id, t.name.clone());
                let body = vec![format!("currently {}", t.status)];
                self.confirm(
                    format!("Retry job {name} #{id}?"),
                    body,
                    ActionRequest::RetryJob(pid, id),
                    false,
                );
            }
            KeyCode::Char('o') => {
                let url = t.url.clone();
                self.open_url(url);
            }
            KeyCode::Char('y') => {
                let url = t.url.clone();
                self.copy_url(url);
            }
            KeyCode::Char('?') => self.popup = Some(Popup::Help),
            _ => {}
        }
    }

    fn close_tab(&mut self) {
        if self.tab < self.tabs.len() {
            let t = self.tabs.remove(self.tab);
            self.outbox.push(Command::UnwatchJob(t.job_id));
            self.tab = self.tab.min(self.tabs.len().saturating_sub(1));
        }
        if self.tabs.is_empty() {
            self.focus = Focus::Stream;
            self.zoom = false;
        }
    }

    /// `⏎` / jump: a job opens its log; a pipeline lists its jobs; anything else shows details.
    pub fn open(&mut self, event: &FollowEvent) {
        match event.kind {
            Kind::Job => self.open_job(event),
            Kind::Pipeline => {
                let id = event.pipeline_id.unwrap_or_default();
                let keys: Vec<String> = self
                    .rows
                    .iter()
                    .rev()
                    .filter(|r| r.kind == Kind::Job && r.pipeline_id == Some(id))
                    .map(|r| r.key.clone())
                    .collect();
                if keys.is_empty() {
                    self.toast(format!("no jobs of pipeline #{id} seen yet"), false);
                } else {
                    self.popup = Some(Popup::Jobs {
                        title: format!(
                            "Pipeline #{id} · {}",
                            event.git_ref.as_deref().unwrap_or("")
                        ),
                        keys,
                        selected: 0,
                    });
                }
            }
            _ => self.popup = Some(self.details(event)),
        }
    }

    fn open_job(&mut self, event: &FollowEvent) {
        let Some(job_id) = event.job_id else { return };
        self.show_log = true;
        self.focus = Focus::Log;
        if let Some(i) = self.tabs.iter().position(|t| t.job_id == job_id) {
            self.tab = i;
            let t = &mut self.tabs[i];
            if t.error.as_ref().is_some_and(|(_, retrying)| !retrying) {
                t.error = None;
                tracing::debug!("job {job_id}: log requested again");
                self.outbox.push(Command::WatchJob {
                    project_id: t.project_id,
                    job_id,
                });
            }
            return;
        }
        tracing::debug!("job {job_id}: log requested");
        self.tabs.push(Tab::new(event));
        self.tab = self.tabs.len() - 1;
        self.outbox.push(Command::WatchJob {
            project_id: event.project_id,
            job_id,
        });
    }

    fn open_url(&mut self, url: Option<String>) {
        match url {
            Some(u) => self.effects.push(Effect::Open(u)),
            None => self.toast("no URL for this row", false),
        }
    }

    fn copy_url(&mut self, url: Option<String>) {
        match url {
            Some(u) => {
                self.toast(format!("copied {u}"), true);
                self.effects.push(Effect::Copy(u));
            }
            None => self.toast("no URL for this row", false),
        }
    }

    fn confirm(&mut self, title: String, body: Vec<String>, action: ActionRequest, danger: bool) {
        self.popup = Some(Popup::Confirm {
            title,
            body,
            action,
            danger,
        });
    }

    fn ci_action(&mut self, retry: bool) {
        let Some(e) = self.selected().cloned() else {
            return;
        };
        let verb = if retry { "Retry" } else { "Cancel" };
        let pid = e.project_id;
        let (title, action) = match (e.kind, e.job_id, e.pipeline_id) {
            (Kind::Job, Some(id), _) => (
                format!("{verb} job {} #{id}?", job_name(&e)),
                if retry {
                    ActionRequest::RetryJob(pid, id)
                } else {
                    ActionRequest::CancelJob(pid, id)
                },
            ),
            (Kind::Pipeline, _, Some(id)) => (
                format!("{verb} pipeline #{id}?"),
                if retry {
                    ActionRequest::RetryPipeline(pid, id)
                } else {
                    ActionRequest::CancelPipeline(pid, id)
                },
            ),
            _ => {
                let key = if retry { "r" } else { "x" };
                self.toast(format!("{key} works on job and pipeline rows"), false);
                return;
            }
        };
        self.confirm(
            title,
            vec![e.summary.clone(), e.project.clone()],
            action,
            false,
        );
    }

    fn item(&self) -> Option<(u64, Kind, i64, String)> {
        let e = self.selected()?;
        let kind = match e.kind {
            Kind::Mr | Kind::Issue => e.kind,
            Kind::Comment => e.on?,
            _ => return None,
        };
        Some((e.project_id, kind, e.iid?, e.summary.clone()))
    }

    fn approve(&mut self, yes: bool) {
        match self.item() {
            Some((pid, Kind::Mr, iid, summary)) => {
                let (verb, action) = if yes {
                    ("Approve", ActionRequest::Approve(pid, iid))
                } else {
                    ("Unapprove", ActionRequest::Unapprove(pid, iid))
                };
                self.confirm(format!("{verb} !{iid}?"), vec![summary], action, false);
            }
            _ => self.toast("a/u work on merge request rows", false),
        }
    }

    fn merge(&mut self) {
        let Some((pid, Kind::Mr, iid, summary)) = self.item() else {
            self.toast("M works on merge request rows", false);
            return;
        };
        let raw = self.item_raw(pid, Kind::Mr, iid);
        let get = |k: &str| {
            raw.as_ref()
                .and_then(|r| r.get(k))
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string()
        };
        let title = raw
            .as_ref()
            .and_then(|r| r.get("title"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(summary);
        let squash = raw
            .as_ref()
            .and_then(|r| r.get("squash"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let remove_branch = raw
            .as_ref()
            .and_then(|r| r.get("force_remove_source_branch"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let sha = get("sha");
        self.popup = Some(Popup::Merge {
            project_id: pid,
            iid,
            title,
            target: get("target_branch"),
            sha: sha.chars().take(8).collect(),
            squash,
            remove_branch,
        });
    }

    fn comment(&mut self) {
        match self.item() {
            Some((pid, on, iid, summary)) => {
                self.popup = Some(Popup::Comment {
                    project_id: pid,
                    on,
                    iid,
                    title: summary,
                    input: String::new(),
                })
            }
            None => self.toast("c works on merge request, issue and comment rows", false),
        }
    }

    fn run_pipeline(&mut self) {
        let sel = self.selected().cloned();
        let pid = sel.as_ref().map(|e| e.project_id).or_else(|| {
            (self.setup.roots.len() == 1).then(|| *self.setup.roots.keys().next().unwrap())
        });
        let Some(pid) = pid else {
            self.toast("select a row of the project to run a pipeline in", false);
            return;
        };
        let git_ref = sel
            .and_then(|e| e.git_ref)
            .filter(|r| !r.is_empty())
            .or_else(|| self.setup.default_branches.get(&pid).cloned())
            .unwrap_or_default();
        self.popup = Some(Popup::Run {
            project_id: pid,
            git_ref,
            variables: String::new(),
            field: 0,
        });
    }

    fn popup_key(&mut self, key: KeyEvent) {
        let Some(popup) = self.popup.take() else {
            return;
        };
        let keep = match popup {
            Popup::Help => match key.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    self.help_scroll += 1;
                    Some(Popup::Help)
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.help_scroll = self.help_scroll.saturating_sub(1);
                    Some(Popup::Help)
                }
                _ => {
                    self.help_scroll = 0;
                    None
                }
            },
            Popup::Confirm {
                title,
                body,
                action,
                danger,
            } => match key.code {
                KeyCode::Char('y') | KeyCode::Enter => {
                    self.outbox.push(Command::Act(action));
                    self.toast(format!("{} …", title.trim_end_matches('?')), true);
                    None
                }
                KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q') => None,
                _ => Some(Popup::Confirm {
                    title,
                    body,
                    action,
                    danger,
                }),
            },
            Popup::Merge {
                project_id: pid,
                iid,
                title,
                target,
                sha,
                mut squash,
                mut remove_branch,
            } => match key.code {
                KeyCode::Char('y') => {
                    self.outbox.push(Command::Act(ActionRequest::Merge {
                        project_id: pid,
                        iid,
                        squash,
                        remove_source_branch: remove_branch,
                    }));
                    self.toast(format!("merging !{iid} …"), true);
                    None
                }
                KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q') => None,
                code => {
                    match code {
                        KeyCode::Char('s') => squash = !squash,
                        KeyCode::Char('d') => remove_branch = !remove_branch,
                        _ => {}
                    }
                    Some(Popup::Merge {
                        project_id: pid,
                        iid,
                        title,
                        target,
                        sha,
                        squash,
                        remove_branch,
                    })
                }
            },
            Popup::Comment {
                project_id: pid,
                on,
                iid,
                title,
                mut input,
            } => match key.code {
                KeyCode::Esc => None,
                KeyCode::Enter if !input.trim().is_empty() => {
                    self.outbox.push(Command::Act(ActionRequest::Comment {
                        project_id: pid,
                        on,
                        iid,
                        body: input.trim().to_string(),
                    }));
                    self.toast("sending comment …", true);
                    None
                }
                code => {
                    match code {
                        KeyCode::Backspace => {
                            input.pop();
                        }
                        KeyCode::Char(c) => input.push(c),
                        _ => {}
                    }
                    Some(Popup::Comment {
                        project_id: pid,
                        on,
                        iid,
                        title,
                        input,
                    })
                }
            },
            Popup::Run {
                project_id: pid,
                mut git_ref,
                variables: mut vars,
                mut field,
            } => match key.code {
                KeyCode::Esc => None,
                KeyCode::Enter => match parse_variables(&vars) {
                    Ok(vars) if !git_ref.trim().is_empty() => {
                        let r = git_ref.trim().to_string();
                        self.toast(format!("running a pipeline on {r} …"), true);
                        self.outbox.push(Command::Act(ActionRequest::RunPipeline {
                            project_id: pid,
                            git_ref: r,
                            variables: vars,
                        }));
                        None
                    }
                    Ok(_) => {
                        self.toast("the ref is empty", false);
                        Some(Popup::Run {
                            project_id: pid,
                            git_ref,
                            variables: vars,
                            field,
                        })
                    }
                    Err(e) => {
                        self.toast(e, false);
                        Some(Popup::Run {
                            project_id: pid,
                            git_ref,
                            variables: vars,
                            field,
                        })
                    }
                },
                code => {
                    let input = if field == 0 { &mut git_ref } else { &mut vars };
                    match code {
                        KeyCode::Tab | KeyCode::Down | KeyCode::Up | KeyCode::BackTab => {
                            field = 1 - field
                        }
                        KeyCode::Backspace => {
                            input.pop();
                        }
                        KeyCode::Char(c) => input.push(c),
                        _ => {}
                    }
                    Some(Popup::Run {
                        project_id: pid,
                        git_ref,
                        variables: vars,
                        field,
                    })
                }
            },
            Popup::Jobs {
                title,
                keys,
                mut selected,
            } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => None,
                KeyCode::Enter => {
                    let e = keys
                        .get(selected)
                        .and_then(|k| self.rows.iter().find(|r| &r.key == k))
                        .cloned();
                    if let Some(e) = e {
                        self.open_job(&e);
                    }
                    None
                }
                code => {
                    match code {
                        KeyCode::Down | KeyCode::Char('j') => {
                            selected = (selected + 1).min(keys.len().saturating_sub(1))
                        }
                        KeyCode::Up | KeyCode::Char('k') => selected = selected.saturating_sub(1),
                        _ => {}
                    }
                    Some(Popup::Jobs {
                        title,
                        keys,
                        selected,
                    })
                }
            },
            Popup::Details {
                title,
                lines,
                url,
                mut scroll,
            } => match key.code {
                KeyCode::Down | KeyCode::Char('j') => {
                    scroll = (scroll + 1).min(lines.len().saturating_sub(1));
                    Some(Popup::Details {
                        title,
                        lines,
                        url,
                        scroll,
                    })
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    scroll = scroll.saturating_sub(1);
                    Some(Popup::Details {
                        title,
                        lines,
                        url,
                        scroll,
                    })
                }
                KeyCode::Char('o') => {
                    self.open_url(url);
                    None
                }
                _ => None,
            },
        };
        self.popup = keep;
    }

    fn item_raw(&self, project_id: u64, kind: Kind, iid: i64) -> Option<Value> {
        let root = self.setup.roots.get(&project_id)?;
        let store = crate::store::Store::open(&root.join(".gled/gled.db")).ok()?;
        let table = if kind == Kind::Mr {
            "merge_requests"
        } else {
            "issues"
        };
        let raw: String = store
            .connection()
            .query_row(
                &format!("SELECT raw FROM {table} WHERE iid = ?1"),
                [iid],
                |r| r.get(0),
            )
            .ok()?;
        serde_json::from_str(&raw).ok()
    }

    fn recent_notes(&self, project_id: u64, kind: Kind, iid: i64) -> Vec<String> {
        let Some(root) = self.setup.roots.get(&project_id) else {
            return Vec::new();
        };
        let Ok(store) = crate::store::Store::open(&root.join(".gled/gled.db")) else {
            return Vec::new();
        };
        let noteable = if kind == Kind::Mr {
            "MergeRequest"
        } else {
            "Issue"
        };
        let Ok(mut stmt) = store.connection().prepare(
            "SELECT COALESCE(u.username, '?'), n.body FROM notes n LEFT JOIN users u ON u.id = n.author_id
             WHERE n.noteable_type = ?1 AND n.noteable_iid = ?2 AND n.system = 0
             ORDER BY n.created_at DESC LIMIT 3",
        ) else {
            return Vec::new();
        };
        let rows = stmt.query_map(rusqlite::params![noteable, iid], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        });
        match rows {
            Ok(rows) => rows
                .flatten()
                .map(|(who, body)| format!("{who}: {}", excerpt(&body, 70)))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn details(&self, event: &FollowEvent) -> Popup {
        let mut lines = vec![
            event.summary.clone(),
            String::new(),
            format!("project   {}", event.project),
            format!("when      {}", event.at),
        ];
        if let Some(a) = &event.actor {
            lines.push(format!("by        {a}"));
        }
        if let Some(r) = &event.git_ref {
            lines.push(format!("ref       {r}"));
        }
        let item = match event.kind {
            Kind::Mr | Kind::Issue => event.iid.map(|i| (event.kind, i)),
            Kind::Comment => event.on.zip(event.iid),
            _ => None,
        };
        let mut title = format!("{} {}", event.kind.title(), event.reference);
        if let Some((kind, iid)) = item {
            match self.item_raw(event.project_id, kind, iid) {
                Some(raw) => {
                    let s = |k: &str| raw.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    let users = |k: &str| {
                        raw.get(k)
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(|u| u.get("username").and_then(Value::as_str))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                            .unwrap_or_default()
                    };
                    let sigil = if kind == Kind::Mr { "!" } else { "#" };
                    title = format!("{sigil}{iid} {}", s("title"));
                    lines.push(String::new());
                    lines.push(format!("state     {}", s("state")));
                    if kind == Kind::Mr {
                        lines.push(format!(
                            "branches  {} → {}",
                            s("source_branch"),
                            s("target_branch")
                        ));
                        lines.push(format!(
                            "merge     {}",
                            s("detailed_merge_status").replace('_', " ")
                        ));
                        lines.push(format!("reviewers {}", users("reviewers")));
                    }
                    lines.push(format!("assignees {}", users("assignees")));
                    let labels = raw
                        .get("labels")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    lines.push(format!("labels    {labels}"));
                    let notes = self.recent_notes(event.project_id, kind, iid);
                    if !notes.is_empty() {
                        lines.push(String::new());
                        lines.push("latest comments".into());
                        lines.extend(notes.into_iter().map(|n| format!("  {n}")));
                    }
                }
                None => {
                    lines.push(String::new());
                    lines.push("not in the local database yet (gled pull)".into());
                }
            }
        }
        Popup::Details {
            title,
            lines,
            url: event.url.clone(),
            scroll: 0,
        }
    }
}

/// `K=V K2=V2` (spaces or commas) into variables.
pub fn parse_variables(text: &str) -> Result<Vec<(String, String)>, String> {
    text.split([' ', ','])
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) if !k.is_empty() => Ok((k.to_string(), v.to_string())),
            _ => Err(format!("variables are K=V, got {p:?}")),
        })
        .collect()
}
