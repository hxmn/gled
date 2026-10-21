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
use crate::report::{Table, query, render_text};

#[derive(Debug, Subcommand)]
pub enum IssueCmd {
    /// List issues from the local database
    List {
        /// opened, closed or all
        #[arg(long, default_value = "opened")]
        state: String,
        #[arg(long)]
        author: Option<String>,
        #[arg(long)]
        assignee: Option<String>,
        #[arg(long)]
        label: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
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
        IssueCmd::List {
            state,
            author,
            assignee,
            label,
            limit,
        } => {
            let l = Local::open(ctx)?;
            let state = if state == "all" { String::new() } else { state };
            let (author, assignee, label) = (
                author.unwrap_or_default(),
                assignee.unwrap_or_default(),
                label.unwrap_or_default(),
            );
            let t = query(
                &l.store,
                "",
                "SELECT iid, state, title, author, assignees, labels, milestone, updated_at, confidential
                 FROM v_issues
                 WHERE (?1 = '' OR state = ?1)
                   AND (?2 = '' OR author = ?2)
                   AND (?3 = '' OR ',' || COALESCE(assignees, '') || ',' LIKE '%,' || ?3 || ',%')
                   AND (?4 = '' OR ',' || COALESCE(labels, '') || ',' LIKE '%,' || ?4 || ',%')
                 ORDER BY updated_at DESC LIMIT ?5",
                &[&state, &author, &assignee, &label, &limit],
            )?;
            if ctx.out.json {
                ctx.out.json(&crate::report::render_json(&[t]))?;
                return Ok(Exit::Ok);
            }
            if t.rows.is_empty() {
                ctx.out.text("No issues match.")?;
                return Ok(Exit::Ok);
            }
            let mut show = Table::new(
                "",
                &["IID", "STATE", "TITLE", "AUTHOR", "LABELS", "UPDATED"],
            );
            for r in &t.rows {
                let conf = if r[8].as_i64() == Some(1) {
                    " (confidential)"
                } else {
                    ""
                };
                show.rows.push(vec![
                    json!(format!("#{}", r[0])),
                    r[1].clone(),
                    json!(
                        format!("{}{conf}", r[2].as_str().unwrap_or_default())
                            .chars()
                            .take(60)
                            .collect::<String>()
                    ),
                    r[3].clone(),
                    r[5].clone(),
                    json!(build::short_time(r[7].as_str().unwrap_or(""))),
                ]);
            }
            ctx.out.text(&render_text(&[show]))?;
            Ok(Exit::Ok)
        }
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
