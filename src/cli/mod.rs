//! Command-line interface: argument definitions and dispatch.

mod auth;
mod ci;
mod config;
mod diff;
mod doctor;
mod follow;
mod init;
mod issue;
mod job;
mod list;
mod mr;
mod pipeline;
mod progress;
mod project;
mod pull;
mod push;
mod remove;
mod report;
mod restore;
mod scaffold;
mod sql;
mod status;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context as _, Result};
use clap::{ArgAction, ArgGroup, Args, CommandFactory, Parser, Subcommand};

use crate::exit::{Exit, ExitError, exit_for};
use crate::meta::{self, agents, changelog};
use crate::output::{ColorChoice, Output};
use crate::workspace;

#[derive(Debug, Parser)]
#[command(
    name = "gled",
    version,
    about = "GitLab EDitor: mirror GitLab projects locally, edit MRs and issues as files, push changes back, analyze offline",
    arg_required_else_help = true,
    group(ArgGroup::new("meta").args(["changelog", "full_changelog", "agents"]).multiple(false))
)]
pub struct Cli {
    /// Print the changelog for this version
    #[arg(long)]
    pub changelog: bool,

    /// Print the full changelog
    #[arg(long)]
    pub full_changelog: bool,

    /// Write AGENTS.md (how coding agents should use and test gled) into the current directory
    #[arg(long)]
    pub agents: bool,

    #[command(flatten)]
    pub global: GlobalArgs,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Options accepted by every command.
#[derive(Debug, Clone, Args)]
pub struct GlobalArgs {
    /// Run as if gled was started in DIR (repeatable; each is relative to the previous, like git)
    #[arg(short = 'C', value_name = "DIR", global = true, action = ArgAction::Append)]
    pub dir: Vec<PathBuf>,

    /// Machine-readable JSON output
    #[arg(long, global = true)]
    pub json: bool,

    /// More diagnostics on stderr (-v, -vv, -vvv)
    #[arg(short, long, action = ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Only print errors on stderr
    #[arg(short, long, global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Never prompt; fail instead when input would be needed
    #[arg(long, global = true)]
    pub no_input: bool,

    /// When to use colors
    #[arg(long, value_enum, default_value_t, global = true)]
    pub color: ColorChoice,
}

impl GlobalArgs {
    pub fn verbosity(&self) -> i8 {
        if self.quiet {
            -1
        } else {
            self.verbose.min(3) as i8
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Bind this directory to a GitLab project, group or instance
    Init(init::InitArgs),
    /// Fetch GitLab data into the workspace (incremental after the first run)
    Pull(pull::PullArgs),
    /// Show local edits, conflicts and remote changes not yet pulled
    Status(status::StatusArgs),
    /// Show field-level changes of local files
    Diff(diff::DiffArgs),
    /// Discard local edits of files (re-render them from the last pull)
    Restore(restore::RestoreArgs),
    /// Send local edits to GitLab (shows a plan and asks first)
    Push(push::PushArgs),
    /// Watch live activity: MRs, issues, comments, pushes, pipelines, jobs and deployments
    Follow(follow::FollowArgs),
    /// List MRs, issues, pipelines, jobs, artifacts, packages, branches, … with filters and sorting
    #[command(visible_alias = "ls")]
    List(list::ListArgs),
    /// Merge request commands
    #[command(subcommand)]
    Mr(mr::MrCmd),
    /// Issue commands
    #[command(subcommand)]
    Issue(issue::IssueCmd),
    /// Pipelines from the local database
    #[command(subcommand)]
    Pipeline(pipeline::PipelineCmd),
    /// Run, retry or cancel pipelines and jobs
    #[command(subcommand)]
    Ci(ci::CiCmd),
    /// Job logs
    #[command(subcommand)]
    Job(job::JobCmd),
    /// Run read-only SQL over the workspace database (see docs/schema.md)
    Sql(sql::SqlArgs),
    /// Built-in reports over the synced data
    #[command(subcommand)]
    Report(report::ReportCmd),
    /// Clean up stale CI/CD artifacts or packages on GitLab
    #[command(subcommand)]
    Remove(remove::RemoveCmd),
    /// Manage and verify the GitLab token
    #[command(subcommand)]
    Auth(auth::AuthCmd),
    /// Show or change configuration
    #[command(subcommand)]
    Config(config::ConfigCmd),
    /// Diagnose connectivity, TLS, token and workspace problems
    Doctor(doctor::DoctorArgs),
    /// Print a shell completion script
    Completions {
        /// Target shell
        shell: clap_complete::Shell,
    },
}

/// State shared by command handlers.
pub struct Ctx {
    pub global: GlobalArgs,
    pub out: Output,
    /// The effective working directory (`-C` applied).
    pub cwd: PathBuf,
}

impl Ctx {
    /// The workspace chain around the working directory, if any.
    pub fn chain(&self) -> Result<Option<workspace::Chain>> {
        Ok(workspace::discover(&self.cwd)?)
    }

    /// Run a future on a fresh multi-threaded tokio runtime.
    pub fn block_on<F: std::future::Future>(&self, fut: F) -> F::Output {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("cannot start the async runtime")
            .block_on(fut)
    }

    /// Like [`Ctx::chain`], but outside a workspace is an error with a hint.
    pub fn require_chain(&self) -> Result<workspace::Chain> {
        self.chain()?.ok_or_else(|| {
            ExitError::new(
                Exit::Error,
                format!(
                    "{} is not inside a gled workspace; run `gled init` first (or use -C <dir>)",
                    self.cwd.display()
                ),
            )
            .into()
        })
    }
}

/// Entry point used by `main.rs`.
pub fn main() -> ExitCode {
    let cli = Cli::parse();
    crate::logging::init(cli.global.verbosity());
    match run(cli) {
        Ok(exit) => exit.into(),
        Err(err) => {
            let exit = exit_for(&err);
            eprintln!("error: {err:#}");
            exit.into()
        }
    }
}

/// Run a parsed command line.
pub fn run(cli: Cli) -> Result<Exit> {
    let cwd = cli.global.dir.iter().fold(
        std::env::current_dir().context("cannot determine the current directory")?,
        |acc, d| acc.join(d),
    );
    if !cwd.is_dir() {
        return Err(ExitError::usage(format!("not a directory: {}", cwd.display())).into());
    }
    let ctx = Ctx {
        out: Output::new(cli.global.json, cli.global.color),
        global: cli.global,
        cwd,
    };

    let meta_flag = cli.changelog || cli.full_changelog || cli.agents;
    if meta_flag && cli.command.is_some() {
        return Err(ExitError::usage(
            "--changelog, --full-changelog and --agents cannot be combined with a command",
        )
        .into());
    }
    if cli.changelog {
        return print_changelog(&ctx);
    }
    if cli.full_changelog {
        ctx.out.text(&changelog::full(changelog::CHANGELOG))?;
        return Ok(Exit::Ok);
    }
    if cli.agents {
        return write_agents(&ctx);
    }

    match cli.command {
        Some(Command::Init(args)) => init::run(&ctx, args),
        Some(Command::Pull(args)) => pull::run(&ctx, args),
        Some(Command::Push(args)) => push::run(&ctx, args),
        Some(Command::Follow(args)) => follow::run(&ctx, args),
        Some(Command::Remove(cmd)) => remove::run(&ctx, cmd),
        Some(Command::Sql(args)) => sql::run(&ctx, args),
        Some(Command::Report(cmd)) => report::run(&ctx, cmd),
        Some(Command::Status(args)) => status::run(&ctx, args),
        Some(Command::Diff(args)) => diff::run(&ctx, args),
        Some(Command::Restore(args)) => restore::run(&ctx, args),
        Some(Command::List(args)) => list::run(&ctx, args),
        Some(Command::Mr(cmd)) => mr::run(&ctx, cmd),
        Some(Command::Issue(cmd)) => issue::run(&ctx, cmd),
        Some(Command::Pipeline(cmd)) => pipeline::run(&ctx, cmd),
        Some(Command::Ci(cmd)) => ci::run(&ctx, cmd),
        Some(Command::Job(cmd)) => job::run(&ctx, cmd),
        Some(Command::Doctor(args)) => doctor::run(&ctx, args),
        Some(Command::Auth(cmd)) => auth::run(&ctx, cmd),
        Some(Command::Config(cmd)) => config::run(&ctx, cmd),
        Some(Command::Completions { shell }) => {
            let mut cmd = Cli::command();
            clap_complete::generate(shell, &mut cmd, "gled", &mut std::io::stdout());
            Ok(Exit::Ok)
        }
        None => {
            Cli::command().print_help()?;
            Ok(Exit::Usage)
        }
    }
}

fn print_changelog(ctx: &Ctx) -> Result<Exit> {
    match changelog::section_for(changelog::CHANGELOG, meta::VERSION) {
        Some(section) => {
            if ctx.out.json {
                ctx.out.json(&serde_json::json!({
                    "version": meta::VERSION,
                    "changelog": section.text,
                }))?;
            } else {
                ctx.out.text(section.text)?;
            }
            Ok(Exit::Ok)
        }
        None => Err(anyhow::anyhow!(
            "the embedded changelog has no section for {}",
            meta::VERSION
        )),
    }
}

fn write_agents(ctx: &Ctx) -> Result<Exit> {
    let outcome = agents::write(&ctx.cwd)
        .with_context(|| format!("cannot write {}", ctx.cwd.join("AGENTS.md").display()))?;
    let path = ctx.cwd.join("AGENTS.md");
    if ctx.out.json {
        ctx.out.json(&serde_json::json!({
            "path": path,
            "outcome": outcome,
        }))?;
    } else {
        let verb = match outcome {
            agents::Outcome::Created => "Created",
            agents::Outcome::Updated => "Updated the gled section of",
            agents::Outcome::Appended => "Appended a gled section to",
            agents::Outcome::Unchanged => "Already up to date:",
        };
        ctx.out.text(&format!("{verb} {}", path.display()))?;
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
