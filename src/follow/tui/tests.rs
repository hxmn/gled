//! TUI tests: `TestBackend` snapshots and key handling through `App::on_key`.

use std::collections::HashMap;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::app::{App, Focus, Mode, Popup, Setup};
use super::theme::Theme;
use super::ui;
use crate::follow::engine::{ActionReq, Command, LogChunk, Msg, Status};
use crate::follow::{Filters, FollowEvent, Kind, State};

fn setup(ascii: bool) -> Setup {
    Setup {
        title: "acme (group, 3 projects)".into(),
        host: "gitlab.example.com".into(),
        interval: Duration::from_secs(5),
        project_scope: false,
        prefix: Some("acme".into()),
        roots: HashMap::new(),
        default_branches: HashMap::from([(7, "main".to_string())]),
        theme: Theme {
            color: false,
            ascii,
        },
        bell: true,
    }
}

fn ev(key: &str, kind: Kind, state: State, summary: &str, at: &str) -> FollowEvent {
    let id: i64 = key.rsplit(':').next().unwrap().parse().unwrap_or(1);
    FollowEvent {
        key: key.into(),
        at: format!("2026-10-22T{at}Z"),
        kind,
        action: state.word().to_string(),
        state,
        project: "acme/web".into(),
        project_id: 7,
        reference: format!("#{id}"),
        summary: summary.into(),
        actor: Some("alice".into()),
        url: Some(format!("https://gitlab.example.com/acme/web/-/{key}")),
        git_ref: Some("main".into()),
        iid: matches!(kind, Kind::Mr | Kind::Issue | Kind::Comment).then_some(44),
        on: (kind == Kind::Comment).then_some(Kind::Mr),
        pipeline_id: matches!(kind, Kind::Job | Kind::Pipeline).then_some(812),
        job_id: (kind == Kind::Job).then_some(id),
        involves_me: kind == Kind::Mr,
    }
}

fn sample() -> Vec<FollowEvent> {
    vec![
        ev(
            "ev:1",
            Kind::Issue,
            State::Info,
            "#77 opened by dave: Broken link on install page",
            "14:00:33",
        ),
        ev(
            "ev:2",
            Kind::Push,
            State::Info,
            "alice pushed 3 commits to feat/login: \"Add login form\"",
            "14:01:02",
        ),
        ev(
            "ev:3",
            Kind::Mr,
            State::Ok,
            "!44 merged by carol into main",
            "14:01:40",
        ),
        ev(
            "ev:4",
            Kind::Comment,
            State::Info,
            "!45 bob: Should this be async?",
            "14:01:58",
        ),
        ev(
            "job:9124",
            Kind::Job,
            State::Running,
            "build #9124 running · feat/login · 0m41s",
            "14:02:11",
        ),
        ev(
            "pipeline:812",
            Kind::Pipeline,
            State::Running,
            "#812 running · feat/login · 4/9 jobs",
            "14:02:20",
        ),
        ev(
            "job:9123",
            Kind::Job,
            State::Failed,
            "test:unit #9123 failed · main · 2m13s",
            "14:02:29",
        ),
    ]
}

fn app(ascii: bool) -> App {
    let mut a = App::new(setup(ascii), Filters::default());
    a.now = Some("2026-10-22T14:02:31Z".parse().unwrap());
    a.tz = jiff::tz::TimeZone::UTC;
    a.on_msg(Msg::Events(sample()));
    a.on_msg(Msg::Status(Status {
        tick: 1,
        requests: 42,
        projects: 3,
        ..Status::default()
    }));
    a
}

fn key(a: &mut App, code: KeyCode) {
    a.on_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn keys(a: &mut App, s: &str) {
    for c in s.chars() {
        key(a, KeyCode::Char(c));
    }
}

fn render(a: &mut App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| ui::draw(f, a)).unwrap();
    t.backend().to_string()
}

const LOG: &str = "\x1b[0Ksection_start:100:prepare_executor[collapsed=true]\r\x1b[0KPreparing the executor\n\
using docker\n\
\x1b[0Ksection_end:102:prepare_executor\r\x1b[0K\n\
\x1b[0Ksection_start:102:step_script\r\x1b[0KExecuting \"step_script\" stage\n\
$ cargo test\n\
test login::rejects_bad_password ... FAILED\n\
\x1b[0Ksection_end:230:step_script\r\x1b[0K\n\
\x1b[31;1mERROR: Job failed: exit code 101\x1b[0;m\n";

#[test]
fn main_screen() {
    let mut a = app(false);
    insta::assert_snapshot!(render(&mut a, 100, 16));
}

#[test]
fn ascii_screen() {
    let mut a = app(true);
    insta::assert_snapshot!(render(&mut a, 80, 12));
}

#[test]
fn log_split() {
    let mut a = app(false);
    keys(&mut a, " "); // jump …
    let label = a.labels.get("job:9123").unwrap().to_string();
    keys(&mut a, &label);
    assert_eq!(a.focus, Focus::Log);
    a.on_msg(Msg::Log(LogChunk {
        job_id: 9123,
        text: LOG.into(),
        status: "failed".into(),
        finished: true,
    }));
    insta::assert_snapshot!(render(&mut a, 100, 26));
}

#[test]
fn help_overlay() {
    let mut a = app(false);
    key(&mut a, KeyCode::Char('?'));
    insta::assert_snapshot!(render(&mut a, 100, 30));
}

#[test]
fn confirm_dialog() {
    let mut a = app(false);
    key(&mut a, KeyCode::Char('r')); // newest row: the failed job
    insta::assert_snapshot!(render(&mut a, 100, 16));
}

#[test]
fn kind_toggles_and_search() {
    let mut a = app(false);
    assert_eq!(a.view().len(), 7);
    keys(&mut a, "5"); // hide jobs
    assert!(a.view().iter().all(|e| e.kind != Kind::Job));
    keys(&mut a, "0");
    assert_eq!(a.view().len(), 7);
    keys(&mut a, "/async");
    assert_eq!(a.mode, Mode::Search);
    key(&mut a, KeyCode::Enter);
    assert_eq!(a.view().len(), 1);
    key(&mut a, KeyCode::Esc);
    assert_eq!(a.view().len(), 7);
    keys(&mut a, "@");
    assert_eq!(a.view().len(), 1, "only the MR involves me");
}

#[test]
fn jump_labels_open_job_logs() {
    let mut a = app(false);
    let label = a.labels.get("job:9124").unwrap().to_string();
    assert_eq!(label.len(), 2);
    key(&mut a, KeyCode::Char(' '));
    keys(&mut a, &label[..1]);
    assert_eq!(a.mode, Mode::Jump(label[..1].to_string()));
    keys(&mut a, &label[1..]);
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.tabs.len(), 1);
    assert_eq!(a.tabs[0].job_id, 9124);
    assert!(a.outbox.contains(&Command::WatchJob {
        project_id: 7,
        job_id: 9124
    }));
    // Pipeline labels open the jobs popup.
    a.focus = Focus::Stream;
    let pl = a.labels.get("pipeline:812").unwrap().to_string();
    keys(&mut a, &format!(" {pl}"));
    assert!(matches!(&a.popup, Some(Popup::Jobs { keys, .. }) if keys.len() == 2));
    key(&mut a, KeyCode::Enter);
    assert_eq!(a.tabs.len(), 2, "⏎ in the jobs popup opens the newest job");
    // Closing tabs sends unwatch commands.
    key(&mut a, KeyCode::Char('x'));
    assert!(a.outbox.iter().any(|c| matches!(c, Command::UnwatchJob(_))));
}

#[test]
fn actions_ask_first() {
    let mut a = app(false);
    key(&mut a, KeyCode::Char('r'));
    assert!(matches!(a.popup, Some(Popup::Confirm { .. })));
    assert!(a.outbox.is_empty(), "nothing is sent before confirming");
    key(&mut a, KeyCode::Char('n'));
    assert!(a.popup.is_none() && a.outbox.is_empty());
    key(&mut a, KeyCode::Char('r'));
    key(&mut a, KeyCode::Char('y'));
    assert_eq!(a.outbox, [Command::Act(ActionReq::RetryJob(7, 9123))]);

    // Merge: select the MR row, toggle squash, confirm with y (⏎ does nothing).
    a.outbox.clear();
    while a.selected().map(|e| e.kind) != Some(Kind::Mr) {
        key(&mut a, KeyCode::Char('j'));
    }
    key(&mut a, KeyCode::Char('M'));
    key(&mut a, KeyCode::Char('s'));
    key(&mut a, KeyCode::Enter);
    assert!(a.outbox.is_empty());
    key(&mut a, KeyCode::Char('y'));
    assert_eq!(
        a.outbox,
        [Command::Act(ActionReq::Merge {
            pid: 7,
            iid: 44,
            squash: true,
            remove_source_branch: false
        })]
    );

    // Comment.
    a.outbox.clear();
    key(&mut a, KeyCode::Char('c'));
    keys(&mut a, "looks good");
    key(&mut a, KeyCode::Enter);
    assert_eq!(
        a.outbox,
        [Command::Act(ActionReq::Comment {
            pid: 7,
            on: Kind::Mr,
            iid: 44,
            body: "looks good".into()
        })]
    );

    // Run a pipeline with a variable: the ref defaults to the row's ref.
    a.outbox.clear();
    key(&mut a, KeyCode::Char('R'));
    key(&mut a, KeyCode::Tab);
    keys(&mut a, "DEPLOY=1");
    key(&mut a, KeyCode::Enter);
    assert_eq!(
        a.outbox,
        [Command::Act(ActionReq::RunPipeline {
            pid: 7,
            git_ref: "main".into(),
            vars: vec![("DEPLOY".into(), "1".into())]
        })]
    );
}

#[test]
fn selection_stays_put_while_events_arrive() {
    let mut a = app(false);
    keys(&mut a, "jj");
    let key_before = a.selected().unwrap().key.clone();
    assert!(!a.live);
    a.on_msg(Msg::Events(vec![ev(
        "ev:9",
        Kind::Issue,
        State::Info,
        "#78 opened",
        "14:02:40",
    )]));
    assert_eq!(a.selected().unwrap().key, key_before);
    assert_eq!(a.unseen, 1);
    keys(&mut a, "g");
    assert!(a.live && a.unseen == 0);
    assert_eq!(a.selected().unwrap().key, "ev:9");
}

#[test]
fn ci_rows_update_in_place_and_ring_on_failure() {
    let mut a = app(false);
    let before = a.rows.len();
    let label = a.labels.get("job:9124").unwrap().to_string();
    a.on_msg(Msg::Events(vec![ev(
        "job:9124",
        Kind::Job,
        State::Failed,
        "build #9124 failed",
        "14:03:00",
    )]));
    assert_eq!(a.rows.len(), before, "same key replaces the row");
    assert_eq!(a.view()[0].key, "job:9124", "and moves it to the top");
    assert_eq!(
        a.labels.get("job:9124"),
        Some(label.as_str()),
        "labels are stable"
    );
    assert_eq!(
        a.failures, 1,
        "the backlog failure does not count, the live one does"
    );
    assert_eq!(a.effects, [super::Effect::Bell]);
}

#[test]
fn pause_holds_events() {
    let mut a = app(false);
    keys(&mut a, "p");
    a.on_msg(Msg::Events(vec![ev(
        "ev:9",
        Kind::Issue,
        State::Info,
        "#78 opened",
        "14:02:40",
    )]));
    assert_eq!(a.view().len(), 7);
    assert_eq!(a.held.len(), 1);
    keys(&mut a, "p");
    assert_eq!(a.view().len(), 8);
}

#[test]
fn log_panel_keys() {
    let mut a = app(false);
    key(&mut a, KeyCode::Enter); // the failed job
    a.on_msg(Msg::Log(LogChunk {
        job_id: 9123,
        text: LOG.into(),
        status: "failed".into(),
        finished: true,
    }));
    let t = &a.tabs[0];
    assert!(t.follow);
    assert_eq!(
        t.folded,
        [true, false],
        "collapsed=true honoured, failed section open"
    );
    keys(&mut a, "E");
    assert_eq!(
        a.tabs[0].rows.len(),
        3,
        "two headers and the trailing error"
    );
    keys(&mut a, "e/cargo");
    key(&mut a, KeyCode::Enter);
    let t = &a.tabs[0];
    assert_eq!(t.log.lines[t.rows[t.cursor]].plain, "$ cargo test");
    assert!(!t.follow);
    keys(&mut a, "G");
    assert!(a.tabs[0].follow);
    key(&mut a, KeyCode::Tab);
    assert_eq!(a.focus, Focus::Stream);
}

#[test]
fn vars_parse() {
    assert_eq!(
        super::app::parse_vars("A=1, B=two").unwrap(),
        [("A".into(), "1".into()), ("B".into(), "two".into())]
    );
    assert!(super::app::parse_vars("oops").is_err());
}

#[test]
fn base64_encodes() {
    assert_eq!(super::base64(b"https://x"), "aHR0cHM6Ly94");
    assert_eq!(super::base64(b"ab"), "YWI=");
    assert_eq!(super::base64(b"a"), "YQ==");
}

fn open_failed_job(a: &mut App) {
    keys(a, " ");
    let label = a.labels.get("job:9123").unwrap().to_string();
    keys(a, &label);
    assert_eq!(a.focus, Focus::Log);
}

#[test]
fn d_toggles_the_debug_pane_in_stream_and_log() {
    let mut a = app(false);
    keys(&mut a, "d");
    assert!(a.debug);
    open_failed_job(&mut a);
    keys(&mut a, "d");
    assert!(!a.debug);
}

#[test]
fn debug_lines_are_bounded() {
    let mut a = app(false);
    a.push_debug((0..super::app::MAX_DEBUG_LINES + 3).map(|i| format!("l{i}")));
    assert_eq!(a.debug_lines.len(), super::app::MAX_DEBUG_LINES);
    assert_eq!(a.debug_lines.front().unwrap(), "l3");
}

#[test]
fn debug_pane() {
    let mut a = app(false);
    a.push_debug([
        "14:02:30.101 DEBUG poll #1: start".to_string(),
        "14:02:30.512 DEBUG GET https://gitlab.example.com/api/v4/events -> 200 (411 ms)".into(),
        "14:02:31.002 WARN  job 9123: job status: no answer within 15s; retrying".into(),
    ]);
    keys(&mut a, "d");
    insta::assert_snapshot!(render(&mut a, 100, 20));
}

#[test]
fn log_error_replaces_fetching_and_reopen_rewatches() {
    let mut a = app(false);
    open_failed_job(&mut a);
    a.outbox.clear();
    a.on_msg(Msg::LogError {
        job_id: 9123,
        error: "job status: GET …/jobs/9123: 403 Forbidden".into(),
        retrying: false,
    });
    let screen = render(&mut a, 100, 26);
    assert!(!screen.contains("fetching the log"), "{screen}");
    assert!(screen.contains("403 Forbidden"), "{screen}");
    assert!(screen.contains("stopped"), "{screen}");
    // Back to the stream, open the job again: the watcher restarts.
    key(&mut a, KeyCode::Esc);
    open_failed_job(&mut a);
    assert_eq!(
        a.outbox,
        vec![Command::WatchJob {
            project_id: 7,
            job_id: 9123
        }]
    );
    assert!(a.tabs[0].error.is_none());
}

#[test]
fn retrying_log_error_does_not_rewatch_and_clears_on_success() {
    let mut a = app(false);
    open_failed_job(&mut a);
    a.outbox.clear();
    a.on_msg(Msg::LogError {
        job_id: 9123,
        error: "job status: no answer within 15s".into(),
        retrying: true,
    });
    assert!(render(&mut a, 100, 26).contains("retrying every 3s"));
    key(&mut a, KeyCode::Esc);
    open_failed_job(&mut a);
    assert!(a.outbox.is_empty());
    a.on_msg(Msg::Log(LogChunk {
        job_id: 9123,
        text: LOG.into(),
        status: "failed".into(),
        finished: true,
    }));
    assert!(a.tabs[0].error.is_none());
}

#[test]
fn late_events_take_their_place_in_time() {
    let mut a = app(false);
    // An older event arriving after newer ones goes below them, not on top.
    a.on_msg(Msg::Events(vec![ev(
        "ev:9",
        Kind::Push,
        State::Info,
        "late push",
        "13:59:00",
    )]));
    let at: Vec<&str> = a.view().iter().map(|e| e.at.as_str()).collect();
    let mut sorted = at.clone();
    sorted.sort_by(|x, y| y.cmp(x));
    assert_eq!(at, sorted, "newest first by time");
    assert_eq!(a.view().last().unwrap().key, "ev:9");
}

#[test]
fn rows_from_another_day_show_the_date() {
    let mut a = app(false);
    let mut old = ev(
        "ev:8",
        Kind::Push,
        State::Info,
        "yesterday's push",
        "18:42:55",
    );
    old.at = "2026-10-21T18:42:55Z".into();
    a.on_msg(Msg::Events(vec![old]));
    assert_eq!(a.time("2026-10-21T18:42:55Z"), "Oct 21 18:42");
    assert_eq!(a.time("2026-10-22T14:01:02Z"), "14:01:02");
    insta::assert_snapshot!(render(&mut a, 100, 16));
}
