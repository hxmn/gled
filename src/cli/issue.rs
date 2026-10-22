//! `gled issue`: issue commands (plan 0012).

use anyhow::Result;
use clap::Subcommand;
use serde_json::{Value, json};

use super::Ctx;
use super::mr::render_view;
use super::project::{After, Local, Remote, act};
use super::scaffold::{self, NewArgs};
use crate::api::endpoints::write::{self as w, Noteable};
use crate::doc::{Kind, build};
use crate::exit::{Exit, ExitError};

#[derive(Debug, Subcommand)]
pub enum IssueCmd {
    /// List issues (same as `gled list issues`)
    List(Box<super::list::ListOpts>),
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

fn done(ctx: &Ctx, text: String, body: Value) -> Result<Exit> {
    if ctx.out.json {
        ctx.out.json(&body)?;
    } else {
        ctx.out.text(&text)?;
    }
    Ok(Exit::Ok)
}

pub fn run(ctx: &Ctx, cmd: IssueCmd) -> Result<Exit> {
    match cmd {
        IssueCmd::List(opts) => super::list::run_resource(ctx, crate::list::Res::Issues, *opts),
        IssueCmd::View { iid } => {
            let l = Local::open(ctx)?;
            let d = build::issue_document(&l.store, iid, l.build_options())?.ok_or_else(|| {
                ExitError::new(
                    Exit::Error,
                    format!("#{iid} is not in the local database (run `gled pull`)"),
                )
            })?;
            let path = l.store.doc_get("issue", &iid.to_string())?.map(|r| r.path);
            if ctx.out.json {
                ctx.out.json(&json!({"document": d, "path": path}))?;
            } else {
                ctx.out.text(&render_view(&d, path.as_deref(), "#"))?;
            }
            Ok(Exit::Ok)
        }
        IssueCmd::New { title } => scaffold::run(
            ctx,
            Kind::Issue,
            NewArgs {
                title,
                source: None,
                target: None,
            },
        ),
        IssueCmd::Comment { iid, message, yes } => {
            let r = Remote::open(ctx)?;
            let body = act(
                ctx,
                &r,
                "issue comment",
                &format!("#{iid}"),
                &format!("Comment on #{iid}"),
                yes,
                w::create_note(r.local.pid, Noteable::Issue, iid, &message),
                After::Item(Kind::Issue, iid),
            )?;
            done(ctx, format!("Commented on #{iid}"), body)
        }
        IssueCmd::Close { iid, yes } => state_event(ctx, iid, "close", yes),
        IssueCmd::Reopen { iid, yes } => state_event(ctx, iid, "reopen", yes),
    }
}

fn state_event(ctx: &Ctx, iid: i64, ev: &str, yes: bool) -> Result<Exit> {
    let r = Remote::open(ctx)?;
    let verb = if ev == "close" { "Close" } else { "Reopen" };
    let body = act(
        ctx,
        &r,
        &format!("issue {ev}"),
        &format!("#{iid}"),
        &format!("{verb} #{iid}"),
        yes,
        w::update_item(
            r.local.pid,
            Noteable::Issue,
            iid,
            json!({"state_event": ev}),
        ),
        After::Item(Kind::Issue, iid),
    )?;
    done(
        ctx,
        format!(
            "#{iid}: {}",
            body.get("state").and_then(Value::as_str).unwrap_or(ev)
        ),
        body,
    )
}
