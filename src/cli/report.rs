//! `gled report mr-flow|issues|ci|storage` (plan 0011).

use anyhow::Result;
use clap::{Args, Subcommand};

use super::Ctx;
use super::sql::{Format, print, targets};
use crate::config::registry;
use crate::exit::{Exit, ExitError};
use crate::report::Table;
use crate::report::reports::{self, Opts};
use crate::store::Store;

#[derive(Debug, Subcommand)]
pub enum ReportCmd {
    /// Merge speed, review latency, open/stale MRs, reviewer load
    MrFlow(Common),
    /// Issues opened/closed per week, age of open issues, open issues per label
    Issues(Common),
    /// Pipeline success rate and duration, job failure rates, flaky jobs, slow stages
    Ci {
        #[command(flatten)]
        common: Common,
        /// Only pipelines/jobs of this ref
        #[arg(long = "ref")]
        git_ref: Option<String>,
    },
    /// Artifact and package storage by age, job, ref and name; what cleanup would free
    Storage(Common),
}

#[derive(Debug, Args)]
pub struct Common {
    /// Period to report on, e.g. 30d, 12w
    #[arg(long, default_value = "90d")]
    pub since: String,
    /// Output format (--json implies json)
    #[arg(long, value_enum, default_value_t = Format::Table)]
    pub format: Format,
}

pub fn run(ctx: &Ctx, cmd: ReportCmd) -> Result<Exit> {
    let (common, git_ref) = match &cmd {
        ReportCmd::MrFlow(c) | ReportCmd::Issues(c) | ReportCmd::Storage(c) => (c, None),
        ReportCmd::Ci { common, git_ref } => (common, git_ref.clone()),
    };
    let since = registry::parse_duration(&common.since)
        .map_err(|e| ExitError::usage(format!("--since: {e}")))?;
    let since = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::try_from(since)?)?
        .to_string();
    let opts = Opts { since, git_ref };
    let (targets, multi) = targets(ctx)?;
    let mut merged: Vec<Table> = Vec::new();
    for (label, ws) in &targets {
        let store = Store::open_read_only(&ws.db_path())?;
        let tables = match &cmd {
            ReportCmd::MrFlow(_) => reports::mr_flow(&store, &opts)?,
            ReportCmd::Issues(_) => reports::issues(&store, &opts)?,
            ReportCmd::Ci { .. } => reports::ci(&store, &opts)?,
            ReportCmd::Storage(_) => reports::storage(&store, &opts)?,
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
    print(ctx, common.format, &merged)?;
    Ok(Exit::Ok)
}
