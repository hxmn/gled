//! `gled remove artifacts|packages --older-than DURATION` (PLAN-0010, ADR-0009).

use std::collections::BTreeMap;

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::Result;
use clap::{Args, Subcommand};
use indicatif::ProgressBar;
use serde::Serialize;
use serde_json::Value;

use super::{CommandContext, progress};
use crate::api::endpoints::write as w;
use crate::api::{Client, Request};
use crate::auth;
use crate::config::{Config, registry};
use crate::exit::{Exit, ExitError};
use crate::output::human_size;
use crate::remove::{
    self, ArtifactOptions, ArtifactSelection, Deleted, PackageOptions, PackageSelection, SizeSource,
};
use crate::session::{self, Target};
use crate::ui;
use crate::workspace::{self, Kind, Workspace};

/// Spinner while listing jobs or packages; `{prefix}` is `[i/n] ` in a group or instance root.
pub(super) const SCAN: &str = "{spinner} [{elapsed}] {prefix}{wide_msg}";
/// Bar while deleting. `{wide_msg}` goes last so it is truncated to the terminal width.
pub(super) const DELETE: &str = "{spinner} [{elapsed}] [{bar:25}] {pos}/{len} ETA {eta} {wide_msg}";

#[derive(Debug, Subcommand)]
pub enum RemoveCommand {
    /// Delete CI/CD job artifacts older than a duration (job logs are kept)
    Artifacts(ArtifactArgs),
    /// Delete package versions older than a duration
    Packages(PackageArgs),
}

#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// Age threshold, e.g. 7d, 7d8h, 2w, 36h
    #[arg(long, value_name = "DURATION")]
    pub older_than: String,
    /// Show what would be deleted and exit
    #[arg(long)]
    pub dry_run: bool,
    /// Do not ask for confirmation
    #[arg(short, long)]
    pub yes: bool,
}

#[derive(Debug, Args)]
pub struct ArtifactArgs {
    #[command(flatten)]
    pub shared: RemoveArgs,
    /// Only jobs whose ref matches GLOB; a leading ! inverts it (--ref '!main')
    #[arg(long = "ref", value_name = "GLOB")]
    pub git_ref: Option<String>,
    /// Only jobs whose name matches GLOB
    #[arg(long, value_name = "GLOB")]
    pub job: Option<String>,
    /// Also delete artifacts of the latest successful pipeline of each ref
    #[arg(long)]
    pub no_keep_latest_per_ref: bool,
}

#[derive(Debug, Args)]
pub struct PackageArgs {
    #[command(flatten)]
    pub shared: RemoveArgs,
    /// Only this package type (generic, npm, maven, pypi, ...)
    #[arg(long = "type", value_name = "TYPE")]
    pub package_type: Option<String>,
    /// Only packages whose name matches GLOB
    #[arg(long, value_name = "GLOB")]
    pub name: Option<String>,
    /// Keep the newest N versions of every package regardless of age (and of --ref)
    #[arg(long, value_name = "N", default_value_t = 1)]
    pub keep_latest: usize,
    /// Only packages built by a pipeline whose ref matches GLOB; a leading ! inverts it
    /// (--ref '!master' also matches packages published outside CI)
    #[arg(long = "ref", value_name = "GLOB")]
    pub git_ref: Option<String>,
    /// Scan every package: also hidden, processing, pending_destruction and versionless ones,
    /// which GitLab leaves out of its default listing
    #[arg(long)]
    pub all: bool,
}

// GitLab hides these statuses unless a request asks for them (ADR-0018).
const HIDDEN_STATUSES: [&str; 3] = ["hidden", "processing", "pending_destruction"];

enum Selection {
    Artifacts(ArtifactSelection),
    Packages(PackageSelection),
}

struct Unit {
    label: String,
    workspace: Workspace,
    client: Client,
    project_id: u64,
    selection: Selection,
    sizes: SizeSource,
}

impl Unit {
    fn count_size(&self) -> (usize, u64) {
        match &self.selection {
            Selection::Artifacts(s) => (
                s.candidates.len(),
                s.candidates.iter().map(|c| c.size).sum(),
            ),
            Selection::Packages(s) => (
                s.candidates.len(),
                s.candidates.iter().map(|c| c.size).sum(),
            ),
        }
    }
}

#[derive(Serialize)]
struct UnitOutput<'a> {
    project: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    artifacts: Option<&'a ArtifactSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    packages: Option<&'a PackageSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a Deleted>,
}

pub fn run(cx: &CommandContext, command: RemoveCommand) -> Result<Exit> {
    let common = match &command {
        RemoveCommand::Artifacts(a) => &a.shared,
        RemoveCommand::Packages(p) => &p.shared,
    };
    let older = registry::parse_duration(&common.older_than)
        .map_err(|e| ExitError::usage(format!("--older-than: {e}")))?;
    let cutoff = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::try_from(older)?)
        .map_err(|e| ExitError::usage(format!("--older-than: {e}")))?;

    let chain = cx.require_chain()?;
    let root = chain.current.clone();
    let mut projects = Vec::new();
    if root.kind == Kind::Project {
        projects.push(root.clone());
    } else {
        for p in root.store()?.index_list()? {
            if let Ok(c) = workspace::open(&root.root.join(&p.local_dir)) {
                projects.push(c);
            }
        }
    }

    let n = projects.len();
    let pb = progress::spinner(cx, SCAN, &format!("scanning {n} project(s)"));
    let mut units = Vec::new();
    for (i, ws) in projects.iter().enumerate() {
        if let (Some(pb), true) = (&pb, n > 1) {
            pb.set_prefix(format!("[{}/{n}] ", i + 1));
        }
        units.push(select(cx, ws, &command, cutoff, pb.as_ref())?);
    }
    if let Some(pb) = pb {
        pb.finish_and_clear();
    }
    let total: usize = units.iter().map(|u| u.count_size().0).sum();
    let bytes: u64 = units.iter().map(|u| u.count_size().1).sum();
    let what = match command {
        RemoveCommand::Artifacts(_) => "job artifact(s)",
        RemoveCommand::Packages(_) => "package version(s)",
    };
    if !cx.out.json {
        cx.out.text(&render_preview(
            &units,
            &common.older_than,
            cutoff,
            what,
            total,
            bytes,
        ))?;
    }
    if total == 0 || common.dry_run {
        if cx.out.json {
            print_json(cx, &units, &[])?;
        }
        return Ok(exit_for(&units, &[]));
    }
    if !common.yes {
        if ui::interactive(cx.global.no_input) {
            if !ui::confirm(
                &format!("Permanently delete {total} {what} ({})?", human_size(bytes)),
                false,
            )? {
                return Err(ExitError::new(Exit::Error, "aborted; nothing was deleted").into());
            }
        } else {
            if cx.out.json {
                print_json(cx, &units, &[])?;
            }
            return Err(ExitError::new(
                Exit::ConfirmationRequired,
                "confirmation required: re-run with --yes, or --dry-run",
            )
            .into());
        }
    }

    let pb = progress::bar(cx, total as u64, DELETE, "deleting");
    let on_item = || {
        if let Some(pb) = &pb {
            pb.inc(1);
        }
    };
    let mut results = Vec::new();
    for u in &units {
        if let Some(pb) = &pb {
            pb.set_message(format!("{}: deleting {what}", u.label));
        }
        let store = u.workspace.store()?;
        let d = match &u.selection {
            Selection::Artifacts(s) => cx.block_on(remove::delete_artifacts(
                &u.client,
                &store,
                u.project_id,
                &s.candidates,
                &on_item,
            )),
            Selection::Packages(s) => cx.block_on(remove::delete_packages(
                &u.client,
                &store,
                u.project_id,
                &s.candidates,
                &on_item,
            )),
        };
        results.push(d);
    }
    if let Some(pb) = &pb {
        pb.finish_and_clear();
    }
    if cx.out.json {
        print_json(cx, &units, &results)?;
    } else {
        let mut lines = Vec::new();
        for (u, d) in units.iter().zip(&results) {
            if u.count_size().0 == 0 {
                continue;
            }
            lines.push(format!(
                "{}: deleted {} {what}, freed {}",
                u.label,
                d.deleted,
                human_size(d.freed)
            ));
            for (id, why) in &d.skipped {
                lines.push(format!("  skipped {id}: {why}"));
            }
            for (id, why) in &d.gone {
                lines.push(format!("  already gone {id}: {why}"));
            }
            for (id, why) in &d.failed {
                lines.push(format!("  FAILED {id}: {why}"));
            }
        }
        cx.out.text(&lines.join("\n"))?;
    }
    Ok(exit_for(&units, &results))
}

fn fetch_all(
    cx: &CommandContext,
    client: &Client,
    request: Request,
    bar: Option<&ProgressBar>,
    label: &str,
    what: &str,
) -> crate::api::Result<Vec<Value>> {
    if let Some(pb) = bar {
        pb.set_message(format!("{label}: listing {what}"));
    }
    cx.block_on(async {
        let mut pager = client.pager(request);
        let mut out = Vec::new();
        while let Some(page) = pager.next_page().await? {
            out.extend(page);
            if let Some(pb) = bar {
                pb.set_message(format!(
                    "{label}: listing {what}, {} so far (page {})",
                    out.len(),
                    pager.pages()
                ));
            }
        }
        Ok(out)
    })
}

fn select(
    cx: &CommandContext,
    workspace: &Workspace,
    command: &RemoveCommand,
    cutoff: jiff::Timestamp,
    bar: Option<&ProgressBar>,
) -> Result<Unit> {
    let chain =
        workspace::discover(&workspace.root)?.ok_or_else(|| ExitError::usage("not a workspace"))?;
    let store = workspace.store()?;
    let label = store
        .meta("project_path")?
        .unwrap_or_else(|| workspace.root.display().to_string());
    if let Some(pb) = bar {
        pb.set_message(format!("{label}: connecting"));
    }
    let pid: u64 = store
        .meta("project_id")?
        .and_then(|p| p.parse().ok())
        .ok_or_else(|| {
            ExitError::usage(format!("{} has no project id", workspace.root.display()))
        })?;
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
    let client = session::client(&cfg, &target, cred.token)?;
    let mut sizes = SizeSource::default();
    let sel = match command {
        RemoveCommand::Artifacts(a) => {
            let jobs = fetch_all(cx, &client, w::project_jobs(pid), bar, &label, "jobs")?;
            let opts = ArtifactOptions {
                cutoff,
                keep_latest_per_ref: !a.no_keep_latest_per_ref,
                ref_glob: a.git_ref.clone(),
                job_glob: a.job.clone(),
            };
            Selection::Artifacts(remove::select_artifacts(&jobs, &opts).map_err(ExitError::usage)?)
        }
        RemoveCommand::Packages(p) => {
            let ty = p.package_type.as_deref();
            let mut listings = vec![(None, "packages".to_string())];
            if p.all {
                listings.extend(
                    HIDDEN_STATUSES.map(|st| (Some(st), format!("packages with status {st}"))),
                );
            }
            let mut lists = Vec::new();
            for (status, what) in listings {
                let req = w::packages(pid, ty, status, p.all);
                match fetch_all(cx, &client, req, bar, &label, &what) {
                    Ok(v) => lists.push(v),
                    // A disabled or forbidden package registry means nothing to delete (ADR-0021).
                    Err(e)
                        if e.status().map(|s| s.as_u16()) == Some(404)
                            || e.status().map(|s| s.as_u16()) == Some(403) =>
                    {
                        break;
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            let pkgs = remove::merge_by_id(lists);
            let opts = PackageOptions {
                cutoff,
                keep_latest: p.keep_latest,
                name_glob: p.name.clone(),
                ref_glob: p.git_ref.clone(),
            };
            let mut s = remove::select_packages(&pkgs, &opts).map_err(ExitError::usage)?;
            let n = s.candidates.len();
            let sized = AtomicUsize::new(0);
            let on_item = || {
                let done = sized.fetch_add(1, Ordering::Relaxed) + 1;
                if let Some(pb) = bar {
                    pb.set_message(format!("{label}: sizing packages {done}/{n}"));
                }
            };
            if let Some(pb) = bar {
                pb.set_message(format!("{label}: sizing packages 0/{n}"));
            }
            let known = remove::local_package_sizes(&store)?;
            sizes = cx.block_on(remove::package_sizes(
                &client, pid, &mut s, &known, &on_item,
            ));
            Selection::Packages(s)
        }
    };
    Ok(Unit {
        label,
        workspace: workspace.clone(),
        client,
        project_id: pid,
        selection: sel,
        sizes,
    })
}

fn print_json(cx: &CommandContext, units: &[Unit], results: &[Deleted]) -> Result<()> {
    let out: Vec<UnitOutput> = units
        .iter()
        .enumerate()
        .map(|(i, u)| UnitOutput {
            project: &u.label,
            artifacts: match &u.selection {
                Selection::Artifacts(s) => Some(s),
                _ => None,
            },
            packages: match &u.selection {
                Selection::Packages(s) => Some(s),
                _ => None,
            },
            result: results.get(i),
        })
        .collect();
    cx.out.json(&out)?;
    Ok(())
}

fn issue_lines(out: &mut Vec<String>, heading: &str, issues: &[remove::PackageIssue]) {
    if issues.is_empty() {
        return;
    }
    out.push(format!("    {heading}: {} version(s)", issues.len()));
    for i in issues.iter().take(20) {
        out.push(format!(
            "      {} {} {} ({}): {}",
            i.package_id, i.name, i.version, i.status, i.error
        ));
    }
    if issues.len() > 20 {
        out.push(format!("      ... and {} more", issues.len() - 20));
    }
}

fn exit_for(units: &[Unit], results: &[Deleted]) -> Exit {
    let size_errors = units.iter().any(|u| match &u.selection {
        Selection::Packages(s) => !s.size_unknown.is_empty(),
        Selection::Artifacts(_) => false,
    });
    if size_errors || results.iter().any(|d| !d.failed.is_empty()) {
        Exit::Partial
    } else {
        Exit::Ok
    }
}

fn breakdown<'a>(items: impl Iterator<Item = (&'a str, u64)>) -> String {
    let mut m: BTreeMap<&str, (usize, u64)> = BTreeMap::new();
    for (k, s) in items {
        let e = m.entry(k).or_default();
        e.0 += 1;
        e.1 += s;
    }
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_by_key(|a| std::cmp::Reverse(a.1.1));
    v.iter()
        .take(8)
        .map(|(k, (n, s))| format!("{k} {n} ({})", human_size(*s)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_preview(
    units: &[Unit],
    older: &str,
    cutoff: jiff::Timestamp,
    what: &str,
    total: usize,
    bytes: u64,
) -> String {
    let mut out = vec![format!(
        "Candidates older than {older} (before {} UTC):",
        crate::doc::build::short_time(&cutoff.to_string())
    )];
    for u in units {
        let (n, size) = u.count_size();
        match &u.selection {
            Selection::Artifacts(s) => {
                if n == 0 && s.kept_latest == 0 {
                    continue;
                }
                let mut dates: Vec<&str> = s
                    .candidates
                    .iter()
                    .map(|c| c.finished_at.as_str())
                    .collect();
                dates.sort();
                out.push(format!(
                    "  {}: {n} {what}, {}{}",
                    u.label,
                    human_size(size),
                    match (dates.first(), dates.last()) {
                        (Some(a), Some(b)) => format!(
                            " (oldest {}, newest {})",
                            &a[..a.len().min(10)],
                            &b[..b.len().min(10)]
                        ),
                        _ => String::new(),
                    }
                ));
                if n > 0 {
                    out.push(format!(
                        "    by ref: {}",
                        breakdown(s.candidates.iter().map(|c| (c.git_ref.as_str(), c.size)))
                    ));
                    out.push(format!(
                        "    by job: {}",
                        breakdown(s.candidates.iter().map(|c| (c.job.as_str(), c.size)))
                    ));
                }
                if s.kept_latest > 0 {
                    out.push(format!(
                        "    kept: {} job(s) ({}) of the latest successful pipeline per ref (use --no-keep-latest-per-ref to include them)",
                        s.kept_latest,
                        human_size(s.kept_latest_size)
                    ));
                }
            }
            Selection::Packages(s) => {
                if n == 0 && s.kept_latest == 0 && !s.has_notes() {
                    continue;
                }
                out.push(format!("  {}: {n} {what}, {}", u.label, human_size(size)));
                if u.sizes.local > 0 {
                    out.push(format!(
                        "    sizes: {} from the last pull, {} fetched",
                        u.sizes.local, u.sizes.fetched
                    ));
                }
                if n > 0 {
                    out.push(format!(
                        "    by ref: {}",
                        breakdown(
                            s.candidates
                                .iter()
                                .map(|c| (c.git_ref.as_deref().unwrap_or("-"), c.size))
                        )
                    ));
                }
                if s.candidates.iter().any(|c| c.status != "default") {
                    out.push(format!(
                        "    by status: {}",
                        breakdown(s.candidates.iter().map(|c| (c.status.as_str(), c.size)))
                    ));
                }
                for c in s.candidates.iter().take(20) {
                    out.push(format!(
                        "    {}/{} {} ({}, {}, {}{})",
                        c.package_type,
                        c.name,
                        c.version,
                        &c.created_at[..c.created_at.len().min(10)],
                        c.git_ref.as_deref().unwrap_or("no ref"),
                        human_size(c.size),
                        if c.status == "default" {
                            String::new()
                        } else {
                            format!(", {}", c.status)
                        }
                    ));
                }
                if s.candidates.len() > 20 {
                    out.push(format!("    ... and {} more", s.candidates.len() - 20));
                }
                if s.kept_latest > 0 {
                    out.push(format!(
                        "    kept: {} newest version(s) (--keep-latest)",
                        s.kept_latest
                    ));
                }
                if s.already_pending > 0 {
                    out.push(format!(
                        "    already pending deletion on GitLab: {} version(s) (left alone)",
                        s.already_pending
                    ));
                }
                issue_lines(&mut out, "already gone (404), skipped", &s.gone);
                issue_lines(
                    &mut out,
                    "WARNING: size unknown (counted as 0)",
                    &s.size_unknown,
                );
            }
        }
    }
    if total == 0 {
        out.push("Nothing to delete.".into());
    } else {
        out.push(format!("Total: {total} {what}, {}", human_size(bytes)));
    }
    out.join("\n")
}
