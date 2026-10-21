//! `gled pull`: fetch GitLab data into the workspace database (plan 0006).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use clap::Args;
use indicatif::{ProgressBar, ProgressStyle};

use super::Ctx;
use crate::api::endpoints::meta;
use crate::api::version;
use crate::auth;
use crate::config::Config;
use crate::exit::{Exit, ExitError};
use crate::session::{self, Target};
use crate::sync::root::{OptionsFor, RootReport, pull_root};
use crate::sync::{self, GroupReport, Options, Progress, ProjectReport};
use crate::workspace::{self, Kind};

#[derive(Debug, Args, Default)]
pub struct PullArgs {
    /// Ignore watermarks: refetch everything and detect items deleted on the server
    #[arg(long)]
    pub full: bool,

    /// Only these resource groups (comma-separated): project, members, labels, milestones, repo,
    /// wiki, mrs, issues, ci, deployments, environments, schedules, variables, packages
    #[arg(long, value_name = "GROUPS")]
    pub only: Option<String>,

    /// Projects pulled in parallel in a group/instance root (default: config pull.jobs)
    #[arg(long, value_name = "N")]
    pub jobs: Option<usize>,
}

/// Result of a pull, ready to print.
pub struct Pulled {
    pub exit: Exit,
    pub json: serde_json::Value,
    pub text: String,
}

pub fn run(ctx: &Ctx, args: PullArgs) -> Result<Exit> {
    let chain = ctx.require_chain()?;
    let pulled = pull_dir(ctx, &chain.current.root, &args)?;
    if ctx.out.json {
        ctx.out.json(&pulled.json)?;
    } else {
        ctx.out.text(&pulled.text)?;
    }
    Ok(pulled.exit)
}

fn spinner(ctx: &Ctx) -> Option<ProgressBar> {
    use std::io::IsTerminal;
    if ctx.out.json || ctx.global.quiet || !std::io::stderr().is_terminal() {
        return None;
    }
    let pb = ProgressBar::new_spinner();
    pb.set_style(ProgressStyle::with_template("{spinner} {msg}").expect("valid template"));
    pb.enable_steady_tick(Duration::from_millis(120));
    Some(pb)
}

/// Pull the workspace rooted at `dir` (project, group or instance).
pub fn pull_dir(ctx: &Ctx, dir: &Path, args: &PullArgs) -> Result<Pulled> {
    let chain = workspace::discover(dir)?
        .ok_or_else(|| ExitError::usage(format!("{} is not a gled workspace", dir.display())))?;
    let ws = chain.current.clone();
    let cfg = Config::load(Some(&chain))?;
    let target = chain
        .iter()
        .find_map(|w| Target::from_workspace(w).ok().flatten())
        .ok_or_else(|| ExitError::usage("this workspace has no GitLab URL; re-run `gled init`"))?;
    let cred =
        auth::resolve(Some(&chain), &target.host, |k| std::env::var(k).ok())?.ok_or_else(|| {
            ExitError::new(
                Exit::Error,
                format!("no token for {}; run `gled auth login`", target.host),
            )
        })?;
    let only = match &args.only {
        Some(s) => Some(sync::parse_only(s).map_err(ExitError::usage)?),
        None => None,
    };
    let jobs = args
        .jobs
        .unwrap_or_else(|| cfg.int("pull.jobs").clamp(1, 32) as usize);
    let client = session::client(&cfg, &target, cred.token)?;
    let pb = spinner(ctx);
    let pb2 = pb.clone();
    let progress: Progress = Arc::new(move |project: &str, msg: &str| {
        if let Some(pb) = &pb2 {
            pb.set_message(format!("{project}: {msg}"));
        }
    });

    let result = ctx.block_on(async {
        let md = meta::metadata(&client).await?;
        let v = version::check_supported(&md.version, version::allow_unsupported_from_env())?;
        let opts = Options::from_config(&cfg, v, args.full, only.clone());
        anyhow::Ok(match ws.kind {
            Kind::Project => {
                Either::Project(sync::pull_project(&client, &ws, &opts, progress).await)
            }
            Kind::Group | Kind::Instance => {
                let full = args.full;
                let only = only.clone();
                let opts_for: OptionsFor = Arc::new(move |child| {
                    let cfg = workspace::discover(&child.root)
                        .ok()
                        .flatten()
                        .and_then(|c| Config::load(Some(&c)).ok());
                    match cfg {
                        Some(c) => Options::from_config(&c, v, full, only.clone()),
                        None => opts_default(v, full, only.clone()),
                    }
                });
                Either::Root(pull_root(&client, &ws, &opts, opts_for, jobs, progress).await?)
            }
        })
    });
    if let Some(pb) = pb {
        pb.finish_and_clear();
    }
    Ok(match result? {
        Either::Project(r) => Pulled {
            exit: if r.failed() { Exit::Partial } else { Exit::Ok },
            text: project_text(&r),
            json: serde_json::to_value(&r)?,
        },
        Either::Root(r) => Pulled {
            exit: if r.failed() { Exit::Partial } else { Exit::Ok },
            text: root_text(&r),
            json: serde_json::to_value(&r)?,
        },
    })
}

enum Either {
    Project(ProjectReport),
    Root(RootReport),
}

fn opts_default(
    v: version::GitlabVersion,
    full: bool,
    only: Option<std::collections::BTreeSet<String>>,
) -> Options {
    Options::from_config(&Config::from_layers(&[]), v, full, only)
}

fn group_line(g: &GroupReport) -> String {
    let what = match (&g.error, &g.skipped, &g.detail) {
        (Some(e), _, _) => format!("FAILED: {e}"),
        (None, Some(s), _) => format!("skipped: {s}"),
        (None, None, Some(d)) => d.clone(),
        _ => String::new(),
    };
    let items = if g.error.is_some() || g.skipped.is_some() {
        "-".to_string()
    } else {
        g.items.to_string()
    };
    format!("  {:<13} {:>6}  {}", g.group, items, what)
        .trim_end()
        .to_string()
}

fn project_text(r: &ProjectReport) -> String {
    let mut lines = vec![match &r.error {
        Some(e) => format!("{}: FAILED: {e}", r.dir.display()),
        None => format!(
            "Pulled {} in {:.1}s ({} requests)",
            r.project, r.seconds, r.requests
        ),
    }];
    lines.extend(r.groups.iter().map(group_line));
    lines.join("\n")
}

fn root_text(r: &RootReport) -> String {
    let mut lines = vec![format!(
        "Pulled {} workspace {} ({} projects)",
        r.kind,
        r.root.display(),
        r.projects.len()
    )];
    lines.extend(r.groups.iter().map(group_line));
    for p in &r.new_projects {
        lines.push(format!("  new project initialized: {p}"));
    }
    for p in &r.gone_projects {
        lines.push(format!("  no longer listed (left untouched): {p}"));
    }
    for p in &r.projects {
        if p.failed() {
            lines.push(format!("  FAILED  {}", p.project));
            if let Some(e) = &p.error {
                lines.push(format!("          {e}"));
            }
            for g in p.groups.iter().filter(|g| g.error.is_some()) {
                lines.push(format!("        {}", group_line(g).trim_start()));
            }
        } else {
            lines.push(format!(
                "  ok      {:<40} {:>6.1}s {:>6} requests",
                p.project, p.seconds, p.requests
            ));
        }
    }
    lines.join("\n")
}
