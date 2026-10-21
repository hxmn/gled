//! `gled pipeline list|view` (local) (plan 0012).

use anyhow::Result;
use clap::Subcommand;
use serde_json::json;

use super::Ctx;
use super::project::Local;
use crate::doc::build::short_time;
use crate::exit::{Exit, ExitError};
use crate::report::{Table, query, render_json, render_text};

#[derive(Debug, Subcommand)]
pub enum PipelineCmd {
    /// List pipelines from the local database
    List {
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// success, failed, running, pending, canceled, ...
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
    /// Show a pipeline and its jobs from the local database
    View { id: i64 },
}

pub fn run(ctx: &Ctx, cmd: PipelineCmd) -> Result<Exit> {
    let l = Local::open(ctx)?;
    match cmd {
        PipelineCmd::List {
            git_ref,
            status,
            limit,
        } => {
            let (r, s) = (git_ref.unwrap_or_default(), status.unwrap_or_default());
            let t = query(
                &l.store,
                "",
                "SELECT id, status, ref, sha, source, user, created_at, duration, jobs, failed_jobs FROM v_pipelines
                 WHERE (?1 = '' OR ref = ?1) AND (?2 = '' OR status = ?2)
                 ORDER BY id DESC LIMIT ?3",
                &[&r, &s, &limit],
            )?;
            if ctx.out.json {
                ctx.out.json(&render_json(&[t]))?;
                return Ok(Exit::Ok);
            }
            let mut show = Table::new(
                "",
                &["ID", "STATUS", "REF", "SHA", "CREATED", "DURATION", "JOBS"],
            );
            for p in &t.rows {
                show.rows.push(vec![
                    json!(format!("#{}", p[0])),
                    p[1].clone(),
                    p[2].clone(),
                    json!(
                        p[3].as_str()
                            .unwrap_or("")
                            .chars()
                            .take(8)
                            .collect::<String>()
                    ),
                    json!(short_time(p[6].as_str().unwrap_or(""))),
                    json!(p[7].as_i64().map(|d| format!("{d}s")).unwrap_or_default()),
                    json!(format!("{} ({} failed)", p[8], p[9])),
                ]);
            }
            ctx.out.text(&render_text(&[show]))?;
            Ok(Exit::Ok)
        }
        PipelineCmd::View { id } => {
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
