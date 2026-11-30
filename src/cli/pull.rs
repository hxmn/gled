//! `gled pull`: fetch GitLab data into the workspace database (plan 0006).

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use clap::Args;
use indicatif::ProgressBar;

use super::{Ctx, progress};
use crate::api::endpoints::meta;
use crate::api::version;
use crate::auth;
use crate::config::Config;
use crate::exit::{Exit, ExitError};
use crate::session::{self, Target};
use crate::sync::root::{OptionsFor, RootReport, pull_root};
use crate::sync::{self, GroupReport, Options, Progress, ProjectReport, Step};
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

/// Before anything is counted (connecting, a root's own phases).
pub(super) const SPIN: &str = "{spinner} [{elapsed}] {wide_msg}";
/// Groups (project pull) or projects (root pull) done/total, then what is running.
pub(super) const BAR: &str = "{spinner} [{elapsed}] [{bar:20}] {pos}/{len} {prefix} {wide_msg}";

/// What a running resource group is doing.
#[derive(Debug, Clone, PartialEq)]
enum Doing {
    Started,
    Listed(usize),
    Items(usize, usize),
}

/// One project being pulled: its resource groups started/finished and the running ones.
#[derive(Debug, Default)]
struct ProjectState {
    started: usize,
    done: usize,
    running: Vec<(String, Doing)>,
}

impl ProjectState {
    fn summary(&self) -> String {
        self.running
            .iter()
            .map(|(g, d)| match d {
                Doing::Started => g.clone(),
                Doing::Listed(n) => format!("{g} listing {n}"),
                Doing::Items(done, total) => format!("{g} {done}/{total}"),
            })
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

/// Live state of a pull, fed by [`sync::Step`] events and rendered as one progress line.
#[derive(Debug, Default)]
struct PullView {
    /// `Some(n)` once a root announced its `n` child projects.
    projects_total: Option<usize>,
    projects_done: usize,
    phase: Option<String>,
    /// Projects in start order.
    projects: Vec<(String, ProjectState)>,
}

/// What to draw: `bar` is `Some((pos, len, unit))` when there is something to count.
#[derive(Debug, PartialEq)]
struct Frame {
    bar: Option<(u64, u64, &'static str)>,
    msg: String,
}

impl PullView {
    fn project(&mut self, label: &str) -> &mut ProjectState {
        let i = match self.projects.iter().position(|(l, _)| l == label) {
            Some(i) => i,
            None => {
                self.projects
                    .push((label.to_string(), ProjectState::default()));
                self.projects.len() - 1
            }
        };
        &mut self.projects[i].1
    }

    fn apply(&mut self, label: &str, step: Step<'_>) {
        match step {
            Step::Phase(p) => {
                self.phase = Some(match p {
                    "group" => "pulling group data".to_string(),
                    "users" => "pulling users".to_string(),
                    "projects" => "listing projects".to_string(),
                    other => other.to_string(),
                })
            }
            Step::Projects(n) => {
                self.projects_total = Some(n);
                self.phase = None;
            }
            Step::ProjectDone => {
                self.projects.retain(|(l, _)| l != label);
                self.projects_done += 1;
            }
            Step::Start(g) => {
                let p = self.project(label);
                p.started += 1;
                p.running.push((g.to_string(), Doing::Started));
            }
            Step::Done(g) => {
                let p = self.project(label);
                p.done += 1;
                p.running.retain(|(r, _)| r != g);
            }
            Step::Listed { group, items } => self.set(label, group, Doing::Listed(items)),
            Step::Advance { group, done, total } => {
                self.set(label, group, Doing::Items(done, total))
            }
        }
    }

    fn set(&mut self, label: &str, group: &str, doing: Doing) {
        let p = self.project(label);
        match p.running.iter_mut().find(|(g, _)| g == group) {
            Some(slot) => slot.1 = doing,
            None => p.running.push((group.to_string(), doing)),
        }
    }

    fn frame(&self) -> Frame {
        if let Some(total) = self.projects_total {
            let msg = self
                .projects
                .iter()
                .filter(|(_, p)| !p.running.is_empty())
                .map(|(l, p)| format!("{l}: {}", p.summary()))
                .collect::<Vec<_>>()
                .join(" | ");
            let msg = if msg.is_empty() && self.projects_done < total {
                "starting".to_string()
            } else {
                msg
            };
            return Frame {
                bar: Some((self.projects_done as u64, total as u64, "projects")),
                msg,
            };
        }
        if let Some(phase) = &self.phase {
            return Frame {
                bar: None,
                msg: phase.clone(),
            };
        }
        match self.projects.first() {
            Some((label, p)) if p.started > 0 => Frame {
                bar: Some((p.done as u64, p.started as u64, "groups")),
                msg: format!("{label}: {}", p.summary()),
            },
            _ => Frame {
                bar: None,
                msg: "connecting".into(),
            },
        }
    }
}

/// Wire a [`PullView`] to a progress bar; `None` when progress is disabled.
fn view_progress(ctx: &Ctx) -> (Progress, Option<ProgressBar>) {
    let Some(pb) = progress::spinner(ctx, SPIN, "connecting") else {
        return (sync::no_progress(), None);
    };
    let view = Mutex::new((PullView::default(), false));
    let bar = pb.clone();
    let cb: Progress = Arc::new(move |label: &str, step: Step<'_>| {
        // A poisoned lock only means an earlier callback panicked; keep drawing.
        let mut guard = view.lock().unwrap_or_else(|e| e.into_inner());
        let (v, counting) = &mut *guard;
        v.apply(label, step);
        let f = v.frame();
        // Text first, then numbers and style, so no frame shows a bar with a stale label.
        bar.set_message(f.msg);
        match f.bar {
            Some((pos, len, unit)) => {
                bar.set_prefix(unit);
                bar.set_length(len);
                bar.set_position(pos);
                if !*counting {
                    bar.set_style(progress::bar_style(BAR));
                    *counting = true;
                }
            }
            None if *counting => {
                bar.set_style(progress::style(SPIN));
                *counting = false;
            }
            None => {}
        }
    });
    (cb, Some(pb))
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
    let (progress, pb) = view_progress(ctx);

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

#[cfg(test)]
mod view_tests {
    use super::*;

    fn feed(v: &mut PullView, events: &[(&str, Step<'_>)]) {
        for (l, s) in events {
            v.apply(l, *s);
        }
    }

    #[test]
    fn project_pull_counts_groups_and_shows_running_ones() {
        let mut v = PullView::default();
        assert_eq!(v.frame().msg, "connecting");
        assert_eq!(v.frame().bar, None);
        feed(
            &mut v,
            &[
                ("g/web", Step::Start("labels")),
                ("g/web", Step::Start("mrs")),
                ("g/web", Step::Start("ci")),
                (
                    "g/web",
                    Step::Listed {
                        group: "mrs",
                        items: 200,
                    },
                ),
                ("g/web", Step::Done("labels")),
                (
                    "g/web",
                    Step::Advance {
                        group: "ci",
                        done: 3,
                        total: 40,
                    },
                ),
            ],
        );
        let f = v.frame();
        assert_eq!(f.bar, Some((1, 3, "groups")));
        assert_eq!(f.msg, "g/web: mrs listing 200 · ci 3/40");
        feed(
            &mut v,
            &[
                (
                    "g/web",
                    Step::Advance {
                        group: "mrs",
                        done: 5,
                        total: 9,
                    },
                ),
                ("g/web", Step::Done("ci")),
                ("g/web", Step::Done("mrs")),
                ("g/web", Step::Start("files")),
            ],
        );
        let f = v.frame();
        assert_eq!(f.bar, Some((3, 4, "groups")), "files joins the count");
        assert_eq!(f.msg, "g/web: files");
    }

    #[test]
    fn root_pull_shows_phases_then_counts_projects() {
        let mut v = PullView::default();
        v.apply("/ws", Step::Phase("group"));
        assert_eq!(
            v.frame(),
            Frame {
                bar: None,
                msg: "pulling group data".into()
            }
        );
        feed(
            &mut v,
            &[("/ws", Step::Phase("projects")), ("/ws", Step::Projects(3))],
        );
        assert_eq!(
            v.frame().msg,
            "starting",
            "no blank frame before projects start"
        );
        feed(
            &mut v,
            &[
                ("g/a", Step::Start("mrs")),
                ("g/b", Step::Start("ci")),
                ("g/b", Step::Done("ci")),
                ("g/b", Step::ProjectDone),
                (
                    "g/a",
                    Step::Advance {
                        group: "mrs",
                        done: 1,
                        total: 2,
                    },
                ),
            ],
        );
        let f = v.frame();
        assert_eq!(f.bar, Some((1, 3, "projects")));
        assert_eq!(f.msg, "g/a: mrs 1/2");
    }
}
