//! `gled job log ID [--follow]`: print a job log (never stored) (PLAN-0012).

use std::io::Write;
use std::time::Duration;

use anyhow::Result;
use clap::Subcommand;
use serde_json::Value;

use super::CommandContext;
use super::project::Remote;
use crate::api::endpoints::actions as a;
use crate::exit::Exit;

#[derive(Debug, Subcommand)]
pub enum JobCommand {
    /// Print the log of a job
    Log {
        id: i64,
        /// Keep printing new output until the job finishes
        #[arg(short, long)]
        follow: bool,
        /// With --follow: give up after this long (e.g. 10m); default: wait until the job ends
        #[arg(long, value_name = "DURATION", requires = "follow")]
        timeout: Option<String>,
        /// Poll interval for --follow, in seconds
        #[arg(long, default_value_t = 2, hide = true)]
        interval: u64,
    },
}

const FINISHED: &[&str] = &["success", "failed", "canceled", "skipped", "manual"];

pub fn run(cx: &CommandContext, command: JobCommand) -> Result<Exit> {
    let JobCommand::Log {
        id,
        follow,
        timeout,
        interval,
    } = command;
    let deadline = match timeout {
        Some(t) => Some(
            std::time::Instant::now()
                + crate::config::registry::parse_duration(&t)
                    .map_err(|e| crate::exit::ExitError::usage(format!("--timeout: {e}")))?,
        ),
        None => None,
    };
    let r = Remote::open(cx)?;
    let pid = r.local.project_id;
    cx.block_on(async {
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
                return anyhow::Ok(Exit::Ok);
            }
            let job = r.client.send(&a::job(pid, id)).await?.body;
            let status = job
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if FINISHED.contains(&status.as_str()) {
                // Output can arrive together with the final status, so read once more (ADR-0021).
                let text = r.client.get_text(&a::job_trace(pid, id)).await?;
                if text.len() > printed {
                    let _ = std::io::stdout()
                        .lock()
                        .write_all(&text.as_bytes()[printed..]);
                }
                eprintln!("\njob {id}: {status}");
                return anyhow::Ok(Exit::Ok);
            }
            if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                eprintln!("\njob {id}: still {status} after --timeout; stopped following");
                return anyhow::Ok(Exit::Error);
            }
            tokio::time::sleep(Duration::from_secs(interval.max(1))).await;
        }
    })
}
