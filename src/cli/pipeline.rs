//! `gled pipeline list|view` (local) (PLAN-0012; `list` is `gled list pipelines`, PLAN-0016).

use anyhow::Result;
use clap::Subcommand;

use super::CommandContext;
use super::project::Local;
use crate::exit::{Exit, ExitError};
use crate::report::{query, render_json, render_text};

#[derive(Debug, Subcommand)]
pub enum PipelineCommand {
    /// List pipelines (same as `gled list pipelines`)
    List(Box<super::list::ListOptions>),
    /// Show a pipeline and its jobs from the local database
    View { id: i64 },
}

pub fn run(cx: &CommandContext, command: PipelineCommand) -> Result<Exit> {
    match command {
        PipelineCommand::List(opts) => {
            super::list::run_resource(cx, crate::list::Resource::Pipelines, *opts)
        }
        PipelineCommand::View { id } => {
            let l = Local::open(cx)?;
            let p = query(
                &l.store,
                "pipeline",
                "SELECT * FROM v_pipelines WHERE id = ?1",
                &[&id],
            )?;
            if p.rows.is_empty() {
                return Err(ExitError::new(
                    Exit::Error,
                    format!("pipeline #{id} is not in the local database (run `gled pull`)"),
                )
                .into());
            }
            let jobs = query(
                &l.store,
                "jobs",
                "SELECT id, stage, name, status, duration, failure_reason, retried, artifacts_size FROM v_jobs
                 WHERE pipeline_id = ?1 ORDER BY id",
                &[&id],
            )?;
            if cx.out.json {
                cx.out.json(&render_json(&[p, jobs]))?;
            } else {
                cx.out.text(&render_text(&[p, jobs]))?;
            }
            Ok(Exit::Ok)
        }
    }
}
