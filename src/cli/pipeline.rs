//! `gled pipeline list|view` (local) (plan 0012; `list` is `gled list pipelines`, plan 0016).

use anyhow::Result;
use clap::Subcommand;

use super::Ctx;
use super::project::Local;
use crate::exit::{Exit, ExitError};
use crate::report::{query, render_json, render_text};

#[derive(Debug, Subcommand)]
pub enum PipelineCmd {
    /// List pipelines (same as `gled list pipelines`)
    List(Box<super::list::ListOpts>),
    /// Show a pipeline and its jobs from the local database
    View { id: i64 },
}

pub fn run(ctx: &Ctx, cmd: PipelineCmd) -> Result<Exit> {
    match cmd {
        PipelineCmd::List(opts) => {
            super::list::run_resource(ctx, crate::list::Res::Pipelines, *opts)
        }
        PipelineCmd::View { id } => {
            let l = Local::open(ctx)?;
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
            if ctx.out.json {
                ctx.out.json(&render_json(&[p, jobs]))?;
            } else {
                ctx.out.text(&render_text(&[p, jobs]))?;
            }
            Ok(Exit::Ok)
        }
    }
}
