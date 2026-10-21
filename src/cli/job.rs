//! `gled job log ID [--follow]`: print a job log (never stored) (plan 0012).

use std::io::Write;
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use serde_json::Value;

use super::Ctx;
use super::project::Remote;
use crate::api::endpoints::actions as a;
use crate::exit::Exit;

#[derive(Debug, Subcommand)]
pub enum JobCmd {
    /// Print the log of a job
    Log {
        id: i64,
        /// Keep printing new output until the job finishes
        #[arg(short, long)]
        follow: bool,
        /// Poll interval for --follow, in seconds
        #[arg(long, default_value_t = 2, hide = true)]
        interval: u64,
    },
}

const FINISHED: &[&str] = &["success", "failed", "canceled", "skipped", "manual"];

pub fn run(ctx: &Ctx, cmd: JobCmd) -> Result<Exit> {
    let JobCmd::Log {
        id,
        follow,
        interval,
    } = cmd;
    let r = Remote::open(ctx)?;
    let pid = r.local.pid;
    ctx.block_on(async {
        let mut printed = 0usize;
        loop {
            let text = r.client.get_text(&a::job_trace(pid, id)).await?;
            if text.len() > printed {
                let mut out = std::io::stdout().lock();
                let _ = out.write_all(&text.as_bytes()[printed..]);
                let _ = out.flush();
                printed = text.len();
            }
            if !follow {
                break;
            }
            let job = r.client.send(&a::job(pid, id)).await?.body;
            let status = job.get("status").and_then(Value::as_str).unwrap_or("");
            if FINISHED.contains(&status) {
                // One last read in case output arrived together with the status change.
                let text = r.client.get_text(&a::job_trace(pid, id)).await?;
                if text.len() > printed {
                    let _ = std::io::stdout()
                        .lock()
                        .write_all(&text.as_bytes()[printed..]);
                }
                eprintln!("\njob {id}: {status}");
                break;
            }
            tokio::time::sleep(Duration::from_secs(interval.max(1))).await;
        }
        anyhow::Ok(())
    })?;
    Ok(Exit::Ok)
}
