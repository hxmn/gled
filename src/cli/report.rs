//! `gled report mr-flow|issues|ci|storage` (PLAN-0011).

use anyhow::Result;
use clap::{Args, Subcommand};

use super::CommandContext;
use super::sql::{Format, print, targets};
use crate::config::registry;
use crate::exit::{Exit, ExitError};
use crate::report::Table;
use crate::report::reports::{self, ReportOptions};
use crate::store::Store;

#[derive(Debug, Subcommand)]
pub enum ReportCommand {
    /// Merge speed, review latency, open/stale MRs, reviewer load
    MrFlow(ReportArgs),
    /// Issues opened/closed per week, age of open issues, open issues per label
    Issues(ReportArgs),
    /// Pipeline success rate and duration, job failure rates, flaky jobs, slow stages
    Ci {
        #[command(flatten)]
        shared: ReportArgs,
        /// Only pipelines/jobs of this ref
        #[arg(long = "ref")]
        git_ref: Option<String>,
    },
    /// Artifact and package storage by age, job, ref and name; what cleanup would free
    Storage(ReportArgs),
}

#[derive(Debug, Args)]
pub struct ReportArgs {
    /// Period to report on, e.g. 30d, 12w
    #[arg(long, default_value = "90d")]
    pub since: String,
    /// Output format (--json implies json)
    #[arg(long, value_enum, default_value_t = Format::Table)]
    pub format: Format,
}

pub fn run(cx: &CommandContext, command: ReportCommand) -> Result<Exit> {
    let (common, git_ref) = match &command {
        ReportCommand::MrFlow(c) | ReportCommand::Issues(c) | ReportCommand::Storage(c) => {
            (c, None)
        }
        ReportCommand::Ci {
            shared: common,
            git_ref,
        } => (common, git_ref.clone()),
    };
    let since = registry::parse_duration(&common.since)
        .map_err(|e| ExitError::usage(format!("--since: {e}")))?;
    let since = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::try_from(since)?)?
        .to_string();
    let opts = ReportOptions { since, git_ref };
    let (targets, multi) = targets(cx)?;
    let mut merged: Vec<Table> = Vec::new();
    for (label, ws) in &targets {
        let store = Store::open_read_only(&ws.db_path())?;
        let tables = match &command {
            ReportCommand::MrFlow(_) => reports::mr_flow(&store, &opts)?,
            ReportCommand::Issues(_) => reports::issues(&store, &opts)?,
            ReportCommand::Ci { .. } => reports::ci(&store, &opts)?,
            ReportCommand::Storage(_) => reports::storage(&store, &opts)?,
        };
        for (i, t) in tables.into_iter().enumerate() {
            let t = if multi {
                t.with_leading("project", label)
            } else {
                t
            };
            match merged.get_mut(i) {
                Some(m) => m.extend(t),
                None => merged.push(t),
            }
        }
    }
    print(cx, common.format, &merged)?;
    Ok(Exit::Ok)
}
