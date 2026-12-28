//! `gled issue`: issue commands (PLAN-0012).

use anyhow::Result;
use clap::Subcommand;
use serde_json::{Value, json};

use super::CommandContext;
use super::mr::render_view;
use super::project::{After, Local, Remote, act};
use super::scaffold::{self, NewArgs};
use crate::api::endpoints::write::{self as w, Noteable};
use crate::doc::{Kind, build};
use crate::exit::{Exit, ExitError};

#[derive(Debug, Subcommand)]
pub enum IssueCommand {
    /// List issues (same as `gled list issues`)
    List(Box<super::list::ListOptions>),
    /// Show one issue from the local database
    View { iid: i64 },
    /// Scaffold issues/new/<slug>.md; `gled push` creates the issue
    New {
        /// Title of the issue
        title: Option<String>,
    },
    /// Add a comment
    Comment {
        iid: i64,
        #[arg(short, long)]
        message: String,
        #[arg(short, long)]
        yes: bool,
    },
    /// Close an issue
    Close {
        iid: i64,
        #[arg(short, long)]
        yes: bool,
    },
    /// Reopen an issue
    Reopen {
        iid: i64,
        #[arg(short, long)]
        yes: bool,
    },
}

fn done(cx: &CommandContext, text: String, body: Value) -> Result<Exit> {
    if cx.out.json {
        cx.out.json(&body)?;
    } else {
        cx.out.text(&text)?;
    }
    Ok(Exit::Ok)
}

pub fn run(cx: &CommandContext, command: IssueCommand) -> Result<Exit> {
    match command {
        IssueCommand::List(opts) => {
            super::list::run_resource(cx, crate::list::Resource::Issues, *opts)
        }
        IssueCommand::View { iid } => {
            let l = Local::open(cx)?;
            let d = build::issue_document(&l.store, iid, l.build_options())?.ok_or_else(|| {
                ExitError::new(
                    Exit::Error,
                    format!("#{iid} is not in the local database (run `gled pull`)"),
                )
            })?;
            let path = l.store.document("issue", &iid.to_string())?.map(|r| r.path);
            if cx.out.json {
                cx.out.json(&json!({"document": d, "path": path}))?;
            } else {
                cx.out.text(&render_view(&d, path.as_deref(), "#"))?;
            }
            Ok(Exit::Ok)
        }
        IssueCommand::New { title } => scaffold::run(
            cx,
            Kind::Issue,
            NewArgs {
                title,
                source: None,
                target: None,
            },
        ),
        IssueCommand::Comment { iid, message, yes } => {
            let r = Remote::open(cx)?;
            let body = act(
                cx,
                &r,
                "issue comment",
                &format!("#{iid}"),
                &format!("Comment on #{iid}"),
                yes,
                w::create_note(r.local.project_id, Noteable::Issue, iid, &message),
                After::Item(Kind::Issue, iid),
            )?;
            done(cx, format!("Commented on #{iid}"), body)
        }
        IssueCommand::Close { iid, yes } => state_event(cx, iid, "close", yes),
        IssueCommand::Reopen { iid, yes } => state_event(cx, iid, "reopen", yes),
    }
}

fn state_event(cx: &CommandContext, iid: i64, event: &str, yes: bool) -> Result<Exit> {
    let r = Remote::open(cx)?;
    let verb = if event == "close" { "Close" } else { "Reopen" };
    let body = act(
        cx,
        &r,
        &format!("issue {event}"),
        &format!("#{iid}"),
        &format!("{verb} #{iid}"),
        yes,
        w::update_item(
            r.local.project_id,
            Noteable::Issue,
            iid,
            json!({"state_event": event}),
        ),
        After::Item(Kind::Issue, iid),
    )?;
    done(
        cx,
        format!(
            "#{iid}: {}",
            body.get("state").and_then(Value::as_str).unwrap_or(event)
        ),
        body,
    )
}
