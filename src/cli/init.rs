//! `gled init`: bind a directory to a project, or recursively to a group or the instance.

use std::io::BufRead;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use clap::Args;
use serde::Serialize;

use super::Ctx;
use super::auth::verify;
use crate::api::endpoints::{groups, projects};
use crate::api::{ApiError, Client};
use crate::auth::{self, Backend, CredSource, glab};
use crate::config::Config;
use crate::exit::{Exit, ExitError};
use crate::init::{self, ChildOutcome, Entity, Filters, Skipped};
use crate::secret::Secret;
use crate::session::{self, Target};
use crate::ui;
use crate::workspace::{self, Kind};

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Directory to initialize (default: the current directory; created if missing)
    #[arg(value_name = "DIR")]
    pub target_dir: Option<PathBuf>,

    /// GitLab URL, e.g. https://gitlab.example.com
    #[arg(long)]
    pub url: Option<String>,

    /// Read the token from the first line of stdin
    #[arg(long, conflicts_with = "token_env")]
    pub token_stdin: bool,

    /// Read the token from this environment variable
    #[arg(long, value_name = "VAR")]
    pub token_env: Option<String>,

    /// Use the token glab has stored for this host
    #[arg(long)]
    pub from_glab: bool,

    /// Where to store the token
    #[arg(long, value_enum)]
    pub store: Option<Backend>,

    /// Project to mirror: full path (group/project) or numeric id
    #[arg(long, conflicts_with_all = ["group", "instance", "search"])]
    pub project: Option<String>,

    /// Find the project by searching your projects for TEXT (must match exactly one)
    #[arg(long, conflicts_with_all = ["group", "instance"])]
    pub search: Option<String>,

    /// Mirror a group recursively: full path or numeric id
    #[arg(long, conflicts_with = "instance")]
    pub group: Option<String>,

    /// Mirror the whole instance recursively (projects you are a member of)
    #[arg(long)]
    pub instance: bool,

    /// Recursive init: only projects whose full path matches GLOB (repeatable)
    #[arg(long, value_name = "GLOB")]
    pub include: Vec<String>,

    /// Recursive init: skip projects whose full path matches GLOB (repeatable)
    #[arg(long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Recursive init: also mirror archived projects
    #[arg(long)]
    pub include_archived: bool,

    /// Instance init: every project visible to the token, not just memberships (self-managed)
    #[arg(long, requires = "instance")]
    pub all_visible: bool,

    /// Do not fetch data after initializing
    #[arg(long)]
    pub no_pull: bool,
}

#[derive(Debug, Serialize)]
struct Report {
    root: PathBuf,
    kind: Kind,
    url: String,
    entity: Option<String>,
    user: String,
    store: Backend,
    children: Vec<ChildOutcome>,
    skipped: Vec<Skipped>,
}

pub fn run(ctx: &Ctx, args: InitArgs) -> Result<Exit> {
    let interactive = ui::interactive(ctx.global.no_input);
    let dir = match &args.target_dir {
        Some(d) => ctx.cwd.join(d),
        None => ctx.cwd.clone(),
    };
    if workspace::is_workspace(&dir) {
        return Err(ExitError::usage(format!(
            "{} is already a gled workspace; use `gled pull` to update it",
            dir.display()
        ))
        .into());
    }
    let ancestors = workspace::discover(nearest_existing(&dir))?;
    if let Some(chain) = &ancestors
        && let Some(p) = chain.iter().find(|w| w.kind == Kind::Project)
    {
        return Err(ExitError::usage(format!(
            "{} is inside the project workspace {}; workspaces can only nest under group or instance roots",
            dir.display(),
            p.root.display()
        ))
        .into());
    }
    let cfg = Config::load(ancestors.as_ref())?;

    // 1. GitLab URL
    let ancestor_target = match &ancestors {
        Some(chain) => chain
            .iter()
            .find_map(|w| Target::from_workspace(w).ok().flatten()),
        None => None,
    };
    let target = match (&args.url, &ancestor_target) {
        (Some(u), _) => Target::from_url(u)?,
        (None, Some(t)) if !interactive => t.clone(),
        (None, default) if interactive => {
            let url = ui::text(
                "GitLab URL:",
                default.as_ref().map(|t| t.display_url()),
                Some("e.g. https://gitlab.example.com or https://gitlab.com"),
            )?;
            Target::from_url(&url)?
        }
        (None, _) => return Err(ExitError::usage("missing --url <gitlab url>").into()),
    };

    // 2. Token
    let (token, inherited) = obtain_token(ctx, &args, &target, ancestors.as_ref(), interactive)?;
    let v = ctx.block_on(verify(&cfg, &target, token.clone()))?;
    eprintln!(
        "Logged in to {} as {} (GitLab {})",
        target.display_url(),
        v.user.username,
        v.version
    );

    // 3. Storage backend
    let backend = choose_backend(&args, inherited, interactive)?;

    // 4. What to mirror
    let client = session::client(&cfg, &target, token.clone())?;
    let entity = ctx.block_on(choose_entity(&client, &args, interactive, &target))?;

    match entity {
        Entity::Project(p) => {
            let path = p.project.path_with_namespace.clone();
            let entity = Entity::Project(p);
            let ws = init::create_root(&dir, &target, &entity, backend, &token)?;
            record_verification(&ws, &target, &v)?;
            let report = Report {
                root: ws.root.clone(),
                kind: Kind::Project,
                url: target.display_url().into(),
                entity: Some(path.clone()),
                user: v.user.username.clone(),
                store: backend,
                children: vec![],
                skipped: vec![],
            };
            finish(ctx, &report, args.no_pull, Exit::Ok)
        }
        entity => {
            let filters = Filters::new(&args.include, &args.exclude, args.include_archived)
                .map_err(ExitError::usage)?;
            let (prefix, label, list) = match &entity {
                Entity::Group(g) => (
                    Some(g.group.full_path.clone()),
                    g.group.full_path.clone(),
                    ctx.block_on(group_projects(&client, g.group.id, args.include_archived))?,
                ),
                _ => {
                    if args.all_visible && target.host == "gitlab.com" {
                        return Err(ExitError::usage(
                            "--all-visible on gitlab.com would mirror every public project; drop it to mirror your memberships",
                        )
                        .into());
                    }
                    (
                        None,
                        target.host.clone(),
                        ctx.block_on(instance_projects(
                            &client,
                            !args.all_visible,
                            args.include_archived,
                        ))?,
                    )
                }
            };
            let planned = init::plan_children(prefix.as_deref(), list, &filters);
            if interactive {
                let ok = ui::confirm(
                    &format!(
                        "Initialize {} with {} project(s) ({} skipped) in {}?",
                        label,
                        planned.children.len(),
                        planned.skipped.len(),
                        dir.display()
                    ),
                    true,
                )?;
                if !ok {
                    return Err(ExitError::new(Exit::Error, "aborted").into());
                }
            }
            let ws = init::create_root(&dir, &target, &entity, backend, &token)?;
            record_verification(&ws, &target, &v)?;
            let filters = crate::sync::root::InitFilters {
                include: args.include.clone(),
                exclude: args.exclude.clone(),
                include_archived: args.include_archived,
                all_visible: args.all_visible,
            };
            ws.store()?
                .meta_set("init_filters", &serde_json::to_string(&filters)?)?;
            let children = init::create_children(&ws, &target, &planned);
            let failed = children
                .iter()
                .any(|c| matches!(c, ChildOutcome::Failed { .. }));
            let report = Report {
                root: ws.root.clone(),
                kind: ws.kind,
                url: target.display_url().into(),
                entity: Some(label),
                user: v.user.username.clone(),
                store: backend,
                children,
                skipped: planned.skipped,
            };
            finish(
                ctx,
                &report,
                args.no_pull,
                if failed { Exit::Partial } else { Exit::Ok },
            )
        }
    }
}

/// The closest existing directory at or above `dir` (for discovery before `dir` exists).
fn nearest_existing(dir: &Path) -> &Path {
    dir.ancestors().find(|d| d.is_dir()).unwrap_or(dir)
}

fn obtain_token(
    ctx: &Ctx,
    args: &InitArgs,
    target: &Target,
    ancestors: Option<&workspace::Chain>,
    interactive: bool,
) -> Result<(Secret, bool)> {
    if args.token_stdin {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .context("cannot read the token from stdin")?;
        let t = Secret::new(line.trim());
        if t.is_empty() {
            return Err(ExitError::usage("stdin did not contain a token").into());
        }
        return Ok((t, false));
    }
    if let Some(var) = &args.token_env {
        let t = std::env::var(var)
            .map_err(|_| ExitError::usage(format!("environment variable {var} is not set")))?;
        return Ok((Secret::new(t.trim()), false));
    }
    if let Some(cred) = auth::resolve(ancestors, &target.host, |k| std::env::var(k).ok())? {
        let inherited = matches!(
            cred.source,
            CredSource::Db { .. } | CredSource::Keyring { .. }
        ) && ancestors.is_some();
        eprintln!("Using the token from {}", cred.source);
        return Ok((cred.token, inherited));
    }
    if let Some(t) = glab::token_for(&target.host) {
        if args.from_glab
            || (interactive && ui::confirm("glab has a token for this host. Use it?", true)?)
        {
            return Ok((t, false));
        }
    } else if args.from_glab {
        return Err(ExitError::usage(format!("glab has no token for {}", target.host)).into());
    }
    if interactive {
        let t = ui::password(&format!(
            "Personal access token for {} (scope `api`; `read_api` for read-only):",
            target.host
        ))?;
        return Ok((Secret::new(t.trim()), false));
    }
    let _ = ctx;
    Err(ExitError::usage(
        "no token: pass --token-stdin or --token-env VAR, set GLED_TOKEN, or use --from-glab",
    )
    .into())
}

fn choose_backend(args: &InitArgs, inherited: bool, interactive: bool) -> Result<Backend> {
    if let Some(b) = args.store {
        if b == Backend::Keyring
            && let Err(e) = auth::keyring::available()
        {
            return Err(ExitError::usage(format!(
                "the OS keyring is not available here ({e}); use --store db or hosts-file"
            ))
            .into());
        }
        return Ok(b);
    }
    if inherited {
        return Ok(Backend::Inherit);
    }
    if !interactive {
        return Ok(Backend::Db);
    }
    let mut options = vec![
        (
            Backend::Db,
            "Workspace database (.gled/gled.db, private to this directory)",
        ),
        (
            Backend::HostsFile,
            "Shared hosts file (~/.config/gled/hosts.toml, all workspaces)",
        ),
    ];
    if auth::keyring::available().is_ok() {
        options.insert(1, (Backend::Keyring, "OS keyring"));
    }
    let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
    let i = ui::select("Where should gled store the token?", labels)?;
    Ok(options[i].0)
}

async fn choose_entity(
    client: &Client,
    args: &InitArgs,
    interactive: bool,
    target: &Target,
) -> Result<Entity> {
    if let Some(p) = &args.project {
        return Ok(Entity::Project(
            projects::get(client, p)
                .await
                .map_err(|e| not_found_hint(&format!("project {p}"), e))?,
        ));
    }
    if let Some(s) = &args.search {
        return Ok(Entity::Project(search_one(client, s, interactive).await?));
    }
    if let Some(g) = &args.group {
        return Ok(Entity::Group(
            groups::get(client, g)
                .await
                .map_err(|e| not_found_hint(&format!("group {g}"), e))?,
        ));
    }
    if args.instance {
        return Ok(Entity::Instance);
    }
    if !interactive {
        return Err(ExitError::usage(
            "say what to mirror: --project PATH, --search TEXT, --group PATH or --instance",
        )
        .into());
    }
    let kinds = [
        "A project",
        "A group (all its projects, recursively)",
        "The whole instance (all your projects)",
    ];
    match ui::select(
        &format!("What should this directory mirror from {}?", target.host),
        kinds.to_vec(),
    )? {
        0 => {
            let input = ui::text(
                "Project path or search text:",
                None,
                Some("group/project, a numeric id, part of a name, or empty to list your projects"),
            )?;
            let input = input.trim();
            if !input.is_empty() && (input.contains('/') || input.parse::<u64>().is_ok()) {
                match projects::get(client, input).await {
                    Ok(p) => return Ok(Entity::Project(p)),
                    Err(e) if e.is_not_found() => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(Entity::Project(search_one(client, input, true).await?))
        }
        1 => {
            let path = ui::text("Group path:", None, Some("e.g. acme or acme/backend"))?;
            Ok(Entity::Group(
                groups::get(client, path.trim())
                    .await
                    .map_err(|e| not_found_hint(&format!("group {}", path.trim()), e))?,
            ))
        }
        _ => Ok(Entity::Instance),
    }
}

fn not_found_hint(what: &str, e: ApiError) -> anyhow::Error {
    if e.is_not_found() {
        ExitError::new(
            Exit::Error,
            format!("{what} not found, or the token cannot see it (use the full path, e.g. group/subgroup/project)"),
        )
        .into()
    } else {
        e.into()
    }
}

/// Search the user's projects; exactly one match (or an interactive pick) is required.
async fn search_one(
    client: &Client,
    text: &str,
    interactive: bool,
) -> Result<projects::ProjectWithRaw> {
    let q = projects::ListQuery {
        membership: true,
        search: (!text.is_empty()).then(|| text.to_string()),
        archived: None,
        keyset: false,
    };
    let mut pager = projects::list(client, &q);
    let mut found = Vec::new();
    while let Some(page) = pager.next_page().await? {
        found.extend(projects::decode_all(page)?);
        if found.len() >= 500 {
            break;
        }
    }
    match found.len() {
        0 => {
            Err(ExitError::new(Exit::Error, format!("no project of yours matches {text:?}")).into())
        }
        1 => Ok(found.remove(0)),
        n if interactive => {
            let labels: Vec<String> = found
                .iter()
                .map(|p| p.project.path_with_namespace.clone())
                .collect();
            let i = ui::select(&format!("{n} projects match; pick one:"), labels)?;
            Ok(found.remove(i))
        }
        n => {
            let names: Vec<_> = found
                .iter()
                .take(10)
                .map(|p| p.project.path_with_namespace.as_str())
                .collect();
            Err(ExitError::usage(format!(
                "{n} projects match {text:?} (e.g. {}); use --project PATH",
                names.join(", ")
            ))
            .into())
        }
    }
}

async fn group_projects(
    client: &Client,
    group_id: u64,
    include_archived: bool,
) -> Result<Vec<projects::ProjectWithRaw>> {
    let archived = (!include_archived).then_some(false);
    let raw = groups::projects(client, group_id, archived).all().await?;
    Ok(projects::decode_all(raw)?)
}

async fn instance_projects(
    client: &Client,
    membership: bool,
    include_archived: bool,
) -> Result<Vec<projects::ProjectWithRaw>> {
    let q = projects::ListQuery {
        membership,
        search: None,
        archived: (!include_archived).then_some(false),
        keyset: true,
    };
    let raw = projects::list(client, &q).all().await?;
    Ok(projects::decode_all(raw)?)
}

fn record_verification(
    ws: &workspace::Workspace,
    target: &Target,
    v: &super::auth::Verification,
) -> Result<()> {
    let scopes = v
        .token
        .as_ref()
        .map(|t| serde_json::to_string(&t.scopes))
        .transpose()?;
    ws.store()?.cred_set_verification(
        &target.host,
        v.user.id as i64,
        &v.user.username,
        scopes.as_deref(),
        v.token.as_ref().and_then(|t| t.expires_at.as_deref()),
        &jiff::Timestamp::now().to_string(),
    )?;
    Ok(())
}

/// Print the init report, then pull unless `--no-pull` (combining exit codes).
fn finish(ctx: &Ctx, r: &Report, no_pull: bool, exit: Exit) -> Result<Exit> {
    if no_pull {
        if ctx.out.json {
            ctx.out.json(r)?;
        } else {
            ctx.out.text(&report_text(r, true))?;
        }
        return Ok(exit);
    }
    if !ctx.out.json {
        ctx.out.text(&report_text(r, false))?;
    }
    let pulled = super::pull::pull_dir(ctx, &r.root, &super::pull::PullArgs::default());
    let pulled = match pulled {
        Ok(p) => p,
        Err(e) => {
            if ctx.out.json {
                ctx.out
                    .json(&serde_json::json!({"init": r, "pull": {"error": format!("{e:#}")}}))?;
            }
            return Err(e.context("the workspace was created, but the first pull failed; fix the problem and run `gled pull`"));
        }
    };
    if ctx.out.json {
        ctx.out
            .json(&serde_json::json!({"init": r, "pull": pulled.json}))?;
    } else {
        ctx.out.text(&pulled.text)?;
    }
    Ok(if exit != Exit::Ok { exit } else { pulled.exit })
}

fn report_text(r: &Report, no_pull: bool) -> String {
    let mut lines = Vec::new();
    let entity = r.entity.as_deref().unwrap_or("");
    match r.kind {
        Kind::Project => lines.push(format!(
            "Initialized project workspace for {entity} in {}",
            r.root.display()
        )),
        kind => {
            let created = r
                .children
                .iter()
                .filter(|c| matches!(c, ChildOutcome::Created { .. }))
                .count();
            lines.push(format!(
                "Initialized {kind} workspace for {entity} in {} ({created} project(s))",
                r.root.display()
            ));
            for c in &r.children {
                lines.push(match c {
                    ChildOutcome::Created { path, dir } => {
                        format!("  created   {:<40} {path}", dir.display())
                    }
                    ChildOutcome::AlreadyInitialized { path, dir } => {
                        format!("  existing  {:<40} {path}", dir.display())
                    }
                    ChildOutcome::Failed { path, dir, error } => {
                        format!("  FAILED    {:<40} {path}: {error}", dir.display())
                    }
                });
            }
            for s in &r.skipped {
                lines.push(format!("  skipped   {:<40} {}", s.path, s.reason));
            }
        }
    }
    lines.push(format!(
        "  GitLab: {} as {} (token: {})",
        r.url, r.user, r.store
    ));
    if no_pull {
        lines.push(
            "Next: run `gled pull` to fetch merge requests, issues, wiki and CI data.".into(),
        );
    }
    lines.join("\n")
}
