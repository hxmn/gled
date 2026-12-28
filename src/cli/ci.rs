//! `gled ci run|retry|cancel` (PLAN-0012).

use anyhow::Result;
use clap::Subcommand;
use serde_json::Value;

use super::CommandContext;
use super::project::{After, Remote, act};
use crate::api::endpoints::actions as a;
use crate::exit::{Exit, ExitError};

#[derive(Debug, Subcommand)]
pub enum CiCommand {
    /// Start a new pipeline
    Run {
        /// Branch or tag (default: the project's default branch)
        #[arg(long = "ref")]
        git_ref: Option<String>,
        /// Pipeline variable KEY=VALUE (repeatable)
        #[arg(long = "var", value_name = "KEY=VALUE")]
        vars: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    /// Retry the failed jobs of a pipeline (or one job with --job)
    Retry {
        id: i64,
        /// ID is a job id
        #[arg(long)]
        job: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Cancel a pipeline (or one job with --job)
    Cancel {
        id: i64,
        /// ID is a job id
        #[arg(long)]
        job: bool,
        #[arg(short, long)]
        yes: bool,
    },
}

/// Parse `KEY=VALUE`.
pub fn parse_variable(text: &str) -> Result<(String, String), String> {
    match text.split_once('=') {
        Some((k, v)) if !k.trim().is_empty() => Ok((k.trim().to_string(), v.to_string())),
        _ => Err(format!("expected KEY=VALUE, got {text:?}")),
    }
}

fn pipeline_of(body: &Value) -> Option<i64> {
    body.get("pipeline")
        .and_then(|p| p.get("id"))
        .and_then(Value::as_i64)
        .or_else(|| body.get("id").and_then(Value::as_i64))
}

pub fn run(cx: &CommandContext, command: CiCommand) -> Result<Exit> {
    let r = Remote::open(cx)?;
    let pid = r.local.project_id;
    let (body, text) = match command {
        CiCommand::Run { git_ref, vars, yes } => {
            let vars = vars
                .iter()
                .map(|v| parse_variable(v))
                .collect::<Result<Vec<_>, _>>()
                .map_err(ExitError::usage)?;
            let git_ref = git_ref
                .or_else(|| {
                    r.local.store.project_raw().ok().flatten().and_then(|p| {
                        p.get("default_branch")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                })
                .ok_or_else(|| ExitError::usage("no ref; pass --ref"))?;
            let body = act(
                cx,
                &r,
                "ci run",
                &git_ref,
                &format!("Run a pipeline on {git_ref}"),
                yes,
                a::pipeline_create(pid, &git_ref, &vars),
                After::Nothing,
            )?;
            if let Some(id) = pipeline_of(&body) {
                let _ = cx.block_on(crate::actions::refresh_pipeline(
                    &r.client,
                    &r.local.store,
                    pid,
                    id,
                    r.version.at_least(19, 2),
                ));
            }
            let text = format!(
                "Started pipeline #{} on {git_ref} {}",
                body.get("id").map(|v| v.to_string()).unwrap_or_default(),
                body.get("web_url").and_then(Value::as_str).unwrap_or("")
            );
            (body, text)
        }
        CiCommand::Retry { id, job, yes } => {
            let (what, req) = if job {
                (format!("Retry job {id}"), a::job_retry(pid, id))
            } else {
                (format!("Retry pipeline #{id}"), a::pipeline_retry(pid, id))
            };
            let body = act(
                cx,
                &r,
                "ci retry",
                &id.to_string(),
                &what,
                yes,
                req,
                if job {
                    After::Nothing
                } else {
                    After::Pipeline(id)
                },
            )?;
            if job && let Some(p) = pipeline_of(&body) {
                let _ = cx.block_on(crate::actions::refresh_pipeline(
                    &r.client,
                    &r.local.store,
                    pid,
                    p,
                    r.version.at_least(19, 2),
                ));
            }
            (body, format!("{what}: done"))
        }
        CiCommand::Cancel { id, job, yes } => {
            let (what, req) = if job {
                (format!("Cancel job {id}"), a::job_cancel(pid, id))
            } else {
                (
                    format!("Cancel pipeline #{id}"),
                    a::pipeline_cancel(pid, id),
                )
            };
            let body = act(
                cx,
                &r,
                "ci cancel",
                &id.to_string(),
                &what,
                yes,
                req,
                if job {
                    After::Nothing
                } else {
                    After::Pipeline(id)
                },
            )?;
            (body, format!("{what}: done"))
        }
    };
    if cx.out.json {
        cx.out.json(&body)?;
    } else {
        cx.out.text(&text)?;
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_split_at_the_first_equals_sign() {
        assert_eq!(parse_variable("A=b=c").unwrap(), ("A".into(), "b=c".into()));
        assert_eq!(
            parse_variable("EMPTY=").unwrap(),
            ("EMPTY".into(), String::new())
        );
        assert!(parse_variable("=x").is_err());
        assert!(parse_variable("nokey").is_err());
    }
}
