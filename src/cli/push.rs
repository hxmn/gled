//! `gled push`: plan, confirm, and send local edits to GitLab (ADR-0009, PLAN-0009).

use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use serde::Serialize;

use super::CommandContext;
use super::status::relative_path;
use crate::api::endpoints::meta;
use crate::api::endpoints::write::Owner;
use crate::api::{Client, version};
use crate::auth;
use crate::config::Config;
use crate::doc::build::BuildOptions;
use crate::exit::{Exit, ExitError};
use crate::push::apply::{ApplyContext, PushReport, execute};
use crate::push::{Danger, FilePlan, PlanContext, plan_workspace};
use crate::session::{self, Target};
use crate::ui;
use crate::workspace::{self, Kind, Workspace};

#[derive(Debug, Args)]
pub struct PushArgs {
    /// Only these files (default: every changed file)
    pub paths: Vec<PathBuf>,

    /// Print the plan and exit without changing anything
    #[arg(long)]
    pub dry_run: bool,

    /// Do not ask for confirmation
    #[arg(short, long)]
    pub yes: bool,

    /// With --yes: allow merging merge requests (`state: merged`)
    #[arg(long)]
    pub allow_merge: bool,

    /// With --yes: allow deletions (wiki pages, labels, milestones)
    #[arg(long)]
    pub allow_delete: bool,
}

struct Unit {
    workspace: Workspace,
    label: String,
    client: Client,
    owner: Owner,
    plans: Vec<FilePlan>,
    build: BuildOptions,
}

#[derive(Serialize)]
struct UnitOutput<'a> {
    workspace: &'a str,
    dir: &'a std::path::Path,
    plan: &'a [FilePlan],
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a PushReport>,
}

pub fn run(cx: &CommandContext, args: PushArgs) -> Result<Exit> {
    let chain = cx.require_chain()?;
    let root = chain.current.clone();
    let mut workspaces = vec![root.clone()];
    if root.kind != Kind::Project {
        if !args.paths.is_empty() {
            return Err(ExitError::usage("in a group/instance root, run `gled push` without paths, or run it inside a project").into());
        }
        let store = root.store()?;
        for p in store.index_list()? {
            if let Ok(child) = workspace::open(&root.root.join(&p.local_dir)) {
                workspaces.push(child);
            }
        }
    }
    let only: Option<BTreeSet<String>> = if args.paths.is_empty() {
        None
    } else {
        let mut set = BTreeSet::new();
        for p in &args.paths {
            let (rel, _) = relative_path(cx, &root.root, p).ok_or_else(|| {
                ExitError::usage(format!("{} is outside the workspace", p.display()))
            })?;
            set.insert(rel);
        }
        Some(set)
    };

    let mut units = Vec::new();
    for ws in workspaces {
        if let Some(u) = plan_unit(cx, &ws, only.as_ref())? {
            units.push(u);
        }
    }
    let ops: usize = units
        .iter()
        .flat_map(|u| &u.plans)
        .map(|p| p.ops.len())
        .sum();
    let blocked = units
        .iter()
        .flat_map(|u| &u.plans)
        .filter(|p| p.blocked.is_some())
        .count();
    let dangers: Vec<Danger> = units
        .iter()
        .flat_map(|u| &u.plans)
        .filter(|p| p.blocked.is_none())
        .flat_map(|p| p.ops.iter().filter_map(|o| o.danger()))
        .collect();
    let merges = dangers.iter().filter(|d| **d == Danger::Merge).count();
    let deletes = dangers.iter().filter(|d| **d == Danger::Delete).count();

    if !cx.out.json {
        cx.out
            .text(&render_plan(&units, ops, blocked, merges, deletes))?;
    }
    let blocked_exit = if blocked > 0 { Exit::Blocked } else { Exit::Ok };
    if ops == 0 || args.dry_run {
        if cx.out.json {
            print_json(cx, &units, &[])?;
        }
        return Ok(blocked_exit);
    }

    if args.yes {
        if merges > 0 && !args.allow_merge {
            return refuse(
                cx,
                &units,
                format!("the plan merges {merges} merge request(s); add --allow-merge to confirm"),
            );
        }
        if deletes > 0 && !args.allow_delete {
            return refuse(
                cx,
                &units,
                format!("the plan deletes {deletes} item(s); add --allow-delete to confirm"),
            );
        }
    } else if ui::interactive(cx.global.no_input) {
        if !ui::confirm(&format!("Push {ops} operation(s) to GitLab?"), false)? {
            return Err(ExitError::new(Exit::Error, "aborted; nothing was changed").into());
        }
        if (merges > 0 || deletes > 0)
            && !ui::confirm(
                &format!(
                    "This MERGES {merges} merge request(s) and DELETES {deletes} item(s). Continue?"
                ),
                false,
            )?
        {
            return Err(ExitError::new(Exit::Error, "aborted; nothing was changed").into());
        }
    } else {
        return refuse(cx, &units, "confirmation required: re-run with --yes (and --allow-merge / --allow-delete if the plan needs them), or --dry-run".into());
    }

    let mut reports = Vec::new();
    for u in &units {
        let store = u.workspace.store()?;
        let actx = ApplyContext {
            client: &u.client,
            store: &store,
            root: &u.workspace.root,
            owner: u.owner,
            build: u.build,
        };
        reports.push(cx.block_on(execute(&actx, &u.plans)));
    }
    if cx.out.json {
        print_json(cx, &units, &reports)?;
    } else {
        cx.out.text(&render_results(&units, &reports))?;
    }
    let failed = reports.iter().any(|r| r.any_failed() || r.any_skipped());
    Ok(if failed { Exit::Partial } else { blocked_exit })
}

fn refuse(cx: &CommandContext, units: &[Unit], why: String) -> Result<Exit> {
    if cx.out.json {
        print_json(cx, units, &[])?;
    }
    Err(ExitError::new(Exit::ConfirmationRequired, why).into())
}

fn print_json(cx: &CommandContext, units: &[Unit], reports: &[PushReport]) -> Result<()> {
    let out: Vec<UnitOutput> = units
        .iter()
        .enumerate()
        .map(|(i, u)| UnitOutput {
            workspace: &u.label,
            dir: &u.workspace.root,
            plan: &u.plans,
            result: reports.get(i),
        })
        .collect();
    cx.out.json(&out)?;
    Ok(())
}

fn plan_unit(
    cx: &CommandContext,
    workspace: &Workspace,
    only: Option<&BTreeSet<String>>,
) -> Result<Option<Unit>> {
    let chain = workspace::discover(&workspace.root)?.ok_or_else(|| {
        ExitError::usage(format!("{} is not a workspace", workspace.root.display()))
    })?;
    let store = workspace.store()?;
    let label = store
        .meta("project_path")?
        .or(store.meta("group_path")?)
        .unwrap_or_else(|| workspace.root.display().to_string());
    let owner = match (store.meta("project_id")?, store.meta("group_id")?) {
        (Some(p), _) => Owner::Project(p.parse()?),
        (None, Some(g)) => Owner::Group(g.parse()?),
        _ => return Ok(None),
    };
    if crate::status::local_status(&workspace.root, &store, None)?.is_empty() {
        return Ok(None);
    }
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
    let me = session::username(&chain, &target.host);
    let quick = cfg.str("push.quick_actions").unwrap_or("warn").to_string();
    let plans = cx.block_on(async {
        let md = meta::metadata(&client).await?;
        version::check_supported(&md.version, version::allow_unsupported_from_env())?;
        if let Some(tok) = meta::token_self(&client).await?
            && !tok.can_write()
        {
            return Err(anyhow::Error::new(ExitError::new(
                Exit::Error,
                "the token is read-only (no `api` scope); create a token with `api` and run `gled auth login`",
            )));
        }
        let pctx = PlanContext::new(&client, &store, owner, me.clone(), md.enterprise, quick);
        Ok(plan_workspace(&pctx, &workspace.root, only).await?)
    })?;
    if plans.is_empty() {
        return Ok(None);
    }
    Ok(Some(Unit {
        workspace: workspace.clone(),
        label,
        client,
        owner,
        plans,
        build: BuildOptions {
            system_notes: cfg.bool("render.system_notes"),
        },
    }))
}

fn render_plan(
    units: &[Unit],
    ops: usize,
    blocked: usize,
    merges: usize,
    deletes: usize,
) -> String {
    if units.is_empty() {
        return "Nothing to push.".into();
    }
    let mut out = Vec::new();
    for u in units {
        out.push(format!("Push plan for {}:", u.label));
        for p in &u.plans {
            match &p.blocked {
                Some(why) => out.push(format!("  {}  BLOCKED: {why}", p.path)),
                None => {
                    out.push(format!("  {}", p.path));
                    for o in &p.ops {
                        let marker = if o.danger().is_some() { "!!" } else { "•" };
                        out.push(format!("    {marker} {}", o.describe()));
                    }
                }
            }
            for w in &p.warnings {
                out.push(format!("    warning: {w}"));
            }
        }
    }
    let mut summary = format!("{ops} operation(s)");
    if merges + deletes > 0 {
        summary.push_str(&format!(
            " ({merges} merge(s), {deletes} deletion(s) need explicit confirmation)"
        ));
    }
    if blocked > 0 {
        summary.push_str(&format!("; {blocked} file(s) blocked"));
    }
    out.push(summary);
    out.join("\n")
}

fn render_results(units: &[Unit], reports: &[PushReport]) -> String {
    let mut out = Vec::new();
    for (u, r) in units.iter().zip(reports) {
        if r.files.is_empty() {
            continue;
        }
        out.push(format!("Pushed to {}:", u.label));
        for f in &r.files {
            let ok = f.ops.iter().filter(|o| o.ok).count();
            let mut line = format!("  {:<8} {}", f.status, f.path);
            if let Some(n) = &f.new_path {
                line.push_str(&format!(" → {n}"));
            }
            if !f.ops.is_empty() {
                line.push_str(&format!(" ({ok}/{} operations)", f.ops.len()));
            }
            out.push(line);
            if let Some(m) = &f.message {
                out.push(format!("           {m}"));
            }
            for o in f.ops.iter().filter(|o| !o.ok) {
                out.push(format!(
                    "           failed: {}: {}",
                    o.op,
                    o.error.as_deref().unwrap_or("")
                ));
            }
        }
    }
    if out.is_empty() {
        "Nothing was pushed.".into()
    } else {
        out.join("\n")
    }
}
