//! `gled follow`: live activity of the workspace's project, group or instance (plan 0015).

use std::io::IsTerminal;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::Result;
use clap::Args;
use tokio::sync::mpsc;

use super::Ctx;
use crate::api::endpoints::meta;
use crate::api::version;
use crate::auth;
use crate::config::Config;
use crate::config::registry::parse_duration;
use crate::exit::{Exit, ExitError};
use crate::follow::engine::{self, Engine, Msg, Target};
use crate::follow::{Filters, parse_kinds, plain, tui, ws};
use crate::session;
use crate::workspace::{self, Kind as WsKind};

#[derive(Debug, Args)]
pub struct FollowArgs {
    /// How often to poll GitLab (minimum 2s)
    #[arg(long, value_name = "DURATION", default_value = "5s")]
    pub interval: String,

    /// Start with the activity of this period
    #[arg(long, value_name = "DURATION", default_value = "1h")]
    pub since: String,

    /// Only these kinds (comma-separated): mr, issue, comment, pipeline, job, push, deploy, other
    #[arg(long, value_name = "KINDS", conflicts_with = "hide")]
    pub only: Option<String>,

    /// Hide these kinds (comma-separated)
    #[arg(long, value_name = "KINDS")]
    pub hide: Option<String>,

    /// Only events involving me (authored, assigned, review requested, mentioned, triggered)
    #[arg(long)]
    pub mine: bool,

    /// Stop after this long (default: until Ctrl-C)
    #[arg(long = "for", value_name = "DURATION")]
    pub for_: Option<String>,

    /// Do not write fetched data into the workspace
    #[arg(long)]
    pub no_write: bool,

    /// TUI: don't ring the terminal bell on failures (toggle with `b`)
    #[arg(long)]
    pub no_bell: bool,

    /// TUI: ASCII glyphs and borders (default when the locale is not UTF-8)
    #[arg(long)]
    pub ascii: bool,

    /// Experimental: also listen on GitLab's WebSocket (GraphQL subscriptions) and poll as soon
    /// as a pipeline or job changes; falls back to polling silently
    #[arg(long)]
    pub websocket: bool,
}

fn duration(flag: &str, s: &str) -> Result<Duration> {
    Ok(parse_duration(s).map_err(|e| ExitError::usage(format!("--{flag}: {e}")))?)
}

pub fn run(ctx: &Ctx, args: FollowArgs) -> Result<Exit> {
    let interval = duration("interval", &args.interval)?;
    if interval < Duration::from_secs(2) {
        return Err(ExitError::usage("--interval: the minimum is 2s").into());
    }
    let since = duration("since", &args.since)?;
    let stop_after = args
        .for_
        .as_deref()
        .map(|s| duration("for", s))
        .transpose()?;
    let mut filters = Filters {
        mine: args.mine,
        ..Filters::default()
    };
    if let Some(only) = &args.only {
        filters.kinds = parse_kinds(only).map_err(|e| ExitError::usage(format!("--only: {e}")))?;
    }
    if let Some(hide) = &args.hide {
        for k in parse_kinds(hide).map_err(|e| ExitError::usage(format!("--hide: {e}")))? {
            filters.kinds.remove(&k);
        }
    }

    let chain = ctx.require_chain()?;
    let ws = chain.current.clone();
    let cfg = Config::load(Some(&chain))?;
    let target = chain
        .iter()
        .find_map(|w| session::Target::from_workspace(w).ok().flatten())
        .ok_or_else(|| ExitError::usage("this workspace has no GitLab URL; re-run `gled init`"))?;
    let cred =
        auth::resolve(Some(&chain), &target.host, |k| std::env::var(k).ok())?.ok_or_else(|| {
            ExitError::new(
                Exit::Error,
                format!("no token for {}; run `gled auth login`", target.host),
            )
        })?;
    let me = session::username(&chain, &target.host);
    let ws_cfg = args.websocket.then(|| ws::Config {
        base: target.base_url.clone(),
        token: cred.token.clone(),
        project_ids: Vec::new(),
        ca_file: cfg.path("tls.ca_file"),
        insecure: cfg.bool("tls.insecure"),
    });
    let client = session::follow_client(&cfg, &target, cred.token)?;
    let targets = targets(&ws)?;
    if targets.is_empty() {
        return Err(ExitError::usage(format!(
            "{} has no initialized projects; run `gled pull` first",
            ws.root.display()
        ))
        .into());
    }
    if filters.mine && me.is_none() {
        tracing::warn!("--mine: the token user is unknown; run `gled auth status` to record it");
    }
    let cfg = engine::Config {
        interval,
        since,
        write: !args.no_write,
        me,
        web: target.display_url().to_string(),
        feed_all: ws.kind != WsKind::Project,
        build: crate::doc::build::BuildOptions {
            system_notes: cfg.bool("render.system_notes"),
        },
    };
    let json = ctx.out.json;
    let quiet = ctx.global.quiet;
    let interactive = match choose_mode(
        json,
        std::io::stdin().is_terminal(),
        std::io::stdout().is_terminal(),
        tui::input_available,
    ) {
        Mode::Tui => true,
        Mode::Plain { warning } => {
            if let (Some(w), false) = (warning, quiet) {
                eprintln!("warning: {w}");
            }
            false
        }
    };
    let setup = interactive.then(|| tui::Setup {
        title: match ws.kind {
            WsKind::Project => targets[0].path.clone(),
            kind => {
                let name = chain_name(&ws).unwrap_or_else(|| target.host.clone());
                format!("{name} ({kind}, {} projects)", targets.len())
            }
        },
        host: target.host.clone(),
        interval,
        project_scope: ws.kind == WsKind::Project,
        prefix: (ws.kind == WsKind::Group)
            .then(|| chain_name(&ws))
            .flatten(),
        roots: targets
            .iter()
            .filter_map(|t| Some((t.id, t.root.clone()?)))
            .collect(),
        default_branches: targets
            .iter()
            .filter_map(|t| Some((t.id, default_branch(t.root.as_ref()?)?)))
            .collect(),
        theme: tui::theme::Theme {
            color: ctx.out.color,
            ascii: args.ascii || !tui::theme::utf8_locale(),
        },
        bell: !args.no_bell,
    });

    ctx.block_on(async move {
        let md = meta::metadata(&client).await?;
        version::check_supported(&md.version, version::allow_unsupported_from_env())?;
        let (tx, mut rx) = mpsc::channel(64);
        let (cmd_tx, cmd_rx) = mpsc::channel(8);
        let mut eng = Engine::new(client, cfg, targets.clone());
        let ws_task = ws_cfg.map(|mut w| {
            w.project_ids = targets.iter().map(|t| t.id).collect();
            let connected = Arc::new(AtomicBool::new(false));
            eng.set_websocket(connected.clone());
            tokio::spawn(ws::run(w, cmd_tx.clone(), connected))
        });
        let engine = tokio::spawn(eng.run(tx, Some(cmd_rx)));
        if let Some(setup) = setup {
            let app = tui::App::new(setup, filters);
            let result = tui::run(app, rx, cmd_tx.clone(), stop_after).await;
            if let Some(t) = &ws_task {
                t.abort();
            }
            shutdown(cmd_tx, engine).await;
            return result.map(|()| Exit::Ok);
        }
        let stop = async {
            match stop_after {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(stop);
        let mut last_error: Option<String> = None;
        let mut websocket = false;
        loop {
            tokio::select! {
                _ = &mut stop => break,
                _ = tokio::signal::ctrl_c() => break,
                msg = rx.recv() => match msg {
                    None => break,
                    Some(Msg::Events(events)) => {
                        let shown: Vec<_> = events.into_iter().filter(|e| filters.accepts(e)).collect();
                        if !plain::print(&shown, json) {
                            break; // stdout closed (e.g. `| head`)
                        }
                    }
                    Some(Msg::Status(s)) => {
                        if s.websocket != websocket {
                            websocket = s.websocket;
                            tracing::info!("websocket {}", if websocket { "connected" } else { "disconnected" });
                        }
                        if s.last_error != last_error {
                            if let (Some(e), false) = (&s.last_error, quiet) {
                                eprintln!("warning: {e}");
                            }
                            last_error = s.last_error;
                        }
                    }
                    Some(Msg::Warning(w)) if !quiet => eprintln!("warning: {w}"),
                    Some(_) => {}
                },
            }
        }
        drop(rx);
        if let Some(t) = &ws_task {
                t.abort();
            }
        shutdown(cmd_tx, engine).await;
        anyhow::Ok(Exit::Ok)
    })
}

/// How `follow` shows events.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Tui,
    /// The line-per-event stream; `warning` says why the TUI was skipped on a terminal.
    Plain {
        warning: Option<String>,
    },
}

/// The TUI needs terminals on both ends and a working key reader. `probe` runs only when the TUI
/// would otherwise be picked, so `--json` and pipes never touch the tty.
fn choose_mode(
    json: bool,
    stdin_tty: bool,
    stdout_tty: bool,
    probe: impl FnOnce() -> std::io::Result<()>,
) -> Mode {
    if json || !stdin_tty || !stdout_tty {
        return Mode::Plain { warning: None };
    }
    match probe() {
        Ok(()) => Mode::Tui,
        Err(e) => Mode::Plain {
            warning: Some(format!(
                "cannot read keys from this terminal ({e}); showing the plain stream"
            )),
        },
    }
}

/// Let the engine write pending files; don't hang on a slow GitLab.
async fn shutdown(cmds: mpsc::Sender<engine::Command>, engine: tokio::task::JoinHandle<()>) {
    let _ = cmds.send(engine::Command::Shutdown).await;
    let abort = engine.abort_handle();
    if tokio::time::timeout(Duration::from_secs(30), engine)
        .await
        .is_err()
    {
        abort.abort();
    }
}

/// The group path of a group root.
fn chain_name(ws: &workspace::Workspace) -> Option<String> {
    ws.store().ok()?.meta_get("group_path").ok()?
}

fn default_branch(root: &std::path::Path) -> Option<String> {
    let store = crate::store::Store::open(&root.join(".gled/gled.db")).ok()?;
    let raw = store.project_raw().ok()??;
    raw.get("default_branch")?.as_str().map(str::to_string)
}

/// The projects to watch: this project, or the initialized children of a group/instance root.
fn targets(ws: &workspace::Workspace) -> Result<Vec<Target>> {
    let store = ws.store()?;
    if ws.kind == WsKind::Project {
        let id = store
            .meta_get("project_id")?
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| {
                ExitError::usage("this workspace has no project id; re-run `gled init`")
            })?;
        let path = store.meta_get("project_path")?.unwrap_or_default();
        return Ok(vec![Target {
            id,
            path,
            root: Some(ws.root.clone()),
        }]);
    }
    let mut out = Vec::new();
    for p in store.index_list()? {
        let dir = ws.root.join(&p.local_dir);
        out.push(Target {
            id: p.id as u64,
            path: p.path_with_namespace.clone(),
            root: workspace::is_workspace(&dir).then_some(dir),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn never() -> std::io::Result<()> {
        panic!("the key reader must not be probed")
    }

    #[test]
    fn json_and_pipes_never_probe_the_terminal() {
        let plain = Mode::Plain { warning: None };
        assert_eq!(choose_mode(true, true, true, never), plain);
        assert_eq!(choose_mode(false, false, true, never), plain);
        assert_eq!(choose_mode(false, true, false, never), plain);
    }

    #[test]
    fn terminal_with_a_key_reader_gets_the_tui() {
        assert_eq!(choose_mode(false, true, true, || Ok(())), Mode::Tui);
    }

    #[test]
    fn missing_key_reader_falls_back_with_a_warning() {
        let err = || Err(std::io::Error::other("Failed to initialize input reader"));
        let Mode::Plain { warning: Some(w) } = choose_mode(false, true, true, err) else {
            panic!("expected plain mode with a warning");
        };
        assert!(w.contains("Failed to initialize input reader"), "{w}");
        assert!(w.contains("plain stream"), "{w}");
    }

    #[test]
    fn probing_the_key_reader_does_not_panic() {
        // Regression (plan 0022): without a usable input source, `EventStream::new()` panicked
        // with "reader source not set". The probe must report it as an error instead.
        let _ = tui::input_available();
    }
}
