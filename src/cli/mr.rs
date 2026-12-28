//! `gled mr`: merge request commands (PLAN-0012).

use anyhow::Result;
use clap::Subcommand;
use serde_json::{Value, json};

use super::CommandContext;
use super::project::{After, Local, Remote, act, confirm};
use super::scaffold::{self, NewArgs};
use crate::api::endpoints::actions as a;
use crate::api::endpoints::write::{self as w, Noteable};
use crate::doc::{self, Kind, build};
use crate::exit::{Exit, ExitError};

#[derive(Debug, Subcommand)]
pub enum MrCommand {
    /// List merge requests (same as `gled list mrs`)
    List(Box<super::list::ListOptions>),
    /// Show one merge request from the local database
    View { iid: i64 },
    /// Scaffold mrs/new/<slug>.md; `gled push` creates the merge request
    New {
        /// Title of the merge request
        title: Option<String>,
        /// Source branch (must exist on GitLab when pushing)
        #[arg(long)]
        source: Option<String>,
        /// Target branch (default: the project's default branch)
        #[arg(long)]
        target: Option<String>,
    },
    /// Create a merge request from the current branch of `repo.path`
    Create {
        /// Title (default: the last commit's subject)
        #[arg(long)]
        title: Option<String>,
        /// Target branch (default: the project's default branch)
        #[arg(long)]
        target: Option<String>,
        /// Mark as draft
        #[arg(long)]
        draft: bool,
        /// Push the branch first if GitLab does not have it (`git push -u origin <branch>`)
        #[arg(long)]
        push: bool,
        #[arg(short, long)]
        yes: bool,
    },
    /// Check out a merge request's branch in `repo.path`
    Checkout { iid: i64 },
    /// Approve a merge request
    Approve {
        iid: i64,
        /// Only approve if HEAD is this commit (default: the head known locally)
        #[arg(long)]
        sha: Option<String>,
        #[arg(short, long)]
        yes: bool,
    },
    /// Remove your approval
    Unapprove {
        iid: i64,
        #[arg(short, long)]
        yes: bool,
    },
    /// Merge a merge request
    Merge {
        iid: i64,
        #[arg(long)]
        squash: bool,
        #[arg(long)]
        remove_source_branch: bool,
        /// Merge automatically when the pipeline succeeds
        #[arg(long)]
        auto: bool,
        /// Only merge if HEAD is this commit (default: the head known locally)
        #[arg(long)]
        sha: Option<String>,
        #[arg(short, long)]
        yes: bool,
    },
    /// Rebase the source branch onto the target branch
    Rebase {
        iid: i64,
        #[arg(short, long)]
        yes: bool,
    },
    /// Add a comment
    Comment {
        iid: i64,
        #[arg(short, long)]
        message: String,
        #[arg(short, long)]
        yes: bool,
    },
    /// Close a merge request
    Close {
        iid: i64,
        #[arg(short, long)]
        yes: bool,
    },
    /// Reopen a merge request
    Reopen {
        iid: i64,
        #[arg(short, long)]
        yes: bool,
    },
}

fn head_sha(local: &Local, iid: i64) -> Option<String> {
    local
        .store
        .connection()
        .query_row(
            "SELECT sha FROM merge_requests WHERE iid = ?1",
            [iid],
            |r| r.get(0),
        )
        .ok()
        .flatten()
}

fn done(cx: &CommandContext, text: String, body: Value) -> Result<Exit> {
    if cx.out.json {
        cx.out.json(&body)?;
    } else {
        cx.out.text(&text)?;
    }
    Ok(Exit::Ok)
}

pub fn run(cx: &CommandContext, command: MrCommand) -> Result<Exit> {
    match command {
        MrCommand::List(opts) => super::list::run_resource(cx, crate::list::Resource::Mrs, *opts),
        MrCommand::View { iid } => view(cx, iid),
        MrCommand::New {
            title,
            source,
            target,
        } => scaffold::run(
            cx,
            Kind::Mr,
            NewArgs {
                title,
                source,
                target,
            },
        ),
        MrCommand::Create {
            title,
            target,
            draft,
            push,
            yes,
        } => create(cx, title, target, draft, push, yes),
        MrCommand::Checkout { iid } => checkout(cx, iid),
        MrCommand::Approve { iid, sha, yes } => {
            let r = Remote::open(cx)?;
            let sha = sha.or_else(|| head_sha(&r.local, iid));
            let body = act(
                cx,
                &r,
                "mr approve",
                &format!("!{iid}"),
                &format!("Approve !{iid}"),
                yes,
                a::approve(r.local.project_id, iid, sha.as_deref()),
                After::Item(Kind::Mr, iid),
            )?;
            done(cx, format!("Approved !{iid}"), body)
        }
        MrCommand::Unapprove { iid, yes } => {
            let r = Remote::open(cx)?;
            let body = act(
                cx,
                &r,
                "mr unapprove",
                &format!("!{iid}"),
                &format!("Remove your approval of !{iid}"),
                yes,
                a::unapprove(r.local.project_id, iid),
                After::Item(Kind::Mr, iid),
            )?;
            done(cx, format!("Unapproved !{iid}"), body)
        }
        MrCommand::Merge {
            iid,
            squash,
            remove_source_branch,
            auto,
            sha,
            yes,
        } => {
            let r = Remote::open(cx)?;
            let mut params =
                json!({"squash": squash, "should_remove_source_branch": remove_source_branch});
            if let Some(s) = sha.or_else(|| head_sha(&r.local, iid)) {
                params["sha"] = json!(s);
            }
            if auto {
                params["auto_merge"] = json!(true);
            }
            let what = if auto {
                "Merge !{iid} when its pipeline succeeds"
            } else {
                "MERGE !{iid}"
            }
            .replace("{iid}", &iid.to_string());
            let body = act(
                cx,
                &r,
                "mr merge",
                &format!("!{iid}"),
                &what,
                yes,
                w::merge(r.local.project_id, iid, params),
                After::Item(Kind::Mr, iid),
            )?;
            let state = body.get("state").and_then(Value::as_str).unwrap_or("");
            done(
                cx,
                format!(
                    "!{iid}: {}",
                    if state.is_empty() {
                        "merge requested".into()
                    } else {
                        state.to_string()
                    }
                ),
                body,
            )
        }
        MrCommand::Rebase { iid, yes } => {
            let r = Remote::open(cx)?;
            let body = act(
                cx,
                &r,
                "mr rebase",
                &format!("!{iid}"),
                &format!("Rebase !{iid}"),
                yes,
                a::rebase(r.local.project_id, iid),
                After::Item(Kind::Mr, iid),
            )?;
            done(cx, format!("Rebase of !{iid} started"), body)
        }
        MrCommand::Comment { iid, message, yes } => {
            let r = Remote::open(cx)?;
            let body = act(
                cx,
                &r,
                "mr comment",
                &format!("!{iid}"),
                &format!("Comment on !{iid}"),
                yes,
                w::create_note(r.local.project_id, Noteable::MergeRequest, iid, &message),
                After::Item(Kind::Mr, iid),
            )?;
            done(cx, format!("Commented on !{iid}"), body)
        }
        MrCommand::Close { iid, yes } => state_event(cx, iid, "close", yes),
        MrCommand::Reopen { iid, yes } => state_event(cx, iid, "reopen", yes),
    }
}

fn state_event(cx: &CommandContext, iid: i64, event: &str, yes: bool) -> Result<Exit> {
    let r = Remote::open(cx)?;
    let verb = if event == "close" { "Close" } else { "Reopen" };
    let body = act(
        cx,
        &r,
        &format!("mr {event}"),
        &format!("!{iid}"),
        &format!("{verb} !{iid}"),
        yes,
        w::update_item(
            r.local.project_id,
            Noteable::MergeRequest,
            iid,
            json!({"state_event": event}),
        ),
        After::Item(Kind::Mr, iid),
    )?;
    done(
        cx,
        format!(
            "{}: {}",
            format_args!("!{iid}"),
            body.get("state").and_then(Value::as_str).unwrap_or(event)
        ),
        body,
    )
}

fn view(cx: &CommandContext, iid: i64) -> Result<Exit> {
    let l = Local::open(cx)?;
    let d = build::mr_document(&l.store, iid, l.build_options())?.ok_or_else(|| {
        ExitError::new(
            Exit::Error,
            format!("!{iid} is not in the local database (run `gled pull`)"),
        )
    })?;
    let path = l.store.document("mr", &iid.to_string())?.map(|r| r.path);
    if cx.out.json {
        cx.out.json(&json!({"document": d, "path": path}))?;
        return Ok(Exit::Ok);
    }
    cx.out.text(&render_view(&d, path.as_deref(), "!"))?;
    Ok(Exit::Ok)
}

/// Human summary of an MR/issue document (shared with `gled issue view`).
pub fn render_view(document: &doc::Document, path: Option<&str>, sigil: &str) -> String {
    let m = document.meta.clone().unwrap_or_default();
    let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out = vec![format!(
        "{sigil}{} {}{}  [{}]",
        document.iid.unwrap_or_default(),
        if document.draft { "Draft: " } else { "" },
        document.title,
        document.state
    )];
    let mut line = format!("author: {}", s("author"));
    if document.kind() == Kind::Mr {
        line.push_str(&format!(
            " · {} → {}",
            s("source_branch"),
            document.target_branch.clone().unwrap_or_default()
        ));
    }
    if let Some(ms) = &document.milestone {
        line.push_str(&format!(" · milestone {ms}"));
    }
    out.push(line);
    let mut people = Vec::new();
    if !document.labels.is_empty() {
        people.push(format!("labels: {}", document.labels.join(", ")));
    }
    if !document.assignees.is_empty() {
        people.push(format!("assignees: {}", document.assignees.join(", ")));
    }
    if !document.reviewers.is_empty() {
        people.push(format!("reviewers: {}", document.reviewers.join(", ")));
    }
    if !people.is_empty() {
        out.push(people.join(" · "));
    }
    if let Some(p) = m.get("pipeline") {
        out.push(format!(
            "pipeline: #{} {}",
            p.get("id").map(|v| v.to_string()).unwrap_or_default(),
            p.get("status").and_then(Value::as_str).unwrap_or("")
        ));
    }
    if let Some(a) = m.get("approvals") {
        let by: Vec<String> = a
            .get("approved_by")
            .and_then(Value::as_array)
            .map(|x| {
                x.iter()
                    .filter_map(|u| u.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        out.push(format!(
            "approved: {}{}",
            if a.get("approved") == Some(&Value::Bool(true)) {
                "yes"
            } else {
                "no"
            },
            if by.is_empty() {
                String::new()
            } else {
                format!(" (by {})", by.join(", "))
            }
        ));
    }
    out.push(s("web_url"));
    if !document.description.is_empty() {
        out.push(String::new());
        out.push(document.description.clone());
    }
    let unresolved = document
        .threads
        .iter()
        .filter(|t| t.resolvable && !t.resolved)
        .count();
    let notes: usize = document.threads.iter().map(|t| t.notes.len()).sum();
    out.push(String::new());
    out.push(format!(
        "{} thread(s) ({unresolved} unresolved), {notes} comment(s){}",
        document.threads.len(),
        path.map(|p| format!(" · file: {p}")).unwrap_or_default()
    ));
    out.join("\n")
}

fn create(
    cx: &CommandContext,
    title: Option<String>,
    target: Option<String>,
    draft: bool,
    push: bool,
    yes: bool,
) -> Result<Exit> {
    let r = Remote::open(cx)?;
    let repo = r.local.repo().ok_or_else(|| {
        ExitError::usage(
            "set the path of your local checkout first: `gled config set repo.path /path/to/repo`",
        )
    })?;
    let branch = repo.current_branch()?;
    let target = target
        .or_else(|| {
            r.local.store.project_raw().ok().flatten().and_then(|p| {
                p.get("default_branch")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        })
        .ok_or_else(|| ExitError::usage("no target branch; pass --target"))?;
    if branch == target {
        return Err(ExitError::usage(format!(
            "you are on {target}; switch to the branch you want to merge"
        ))
        .into());
    }
    let title = match title {
        Some(t) => t,
        None => repo.last_subject()?,
    };
    let title = if draft {
        format!("Draft: {title}")
    } else {
        title
    };
    match cx.block_on(r.client.send(&a::branch(r.local.project_id, &branch))) {
        Ok(_) => {}
        Err(e) if e.is_not_found() => {
            if !push {
                return Err(ExitError::usage(format!(
                    "branch {branch} is not on GitLab; push it, or pass --push"
                ))
                .into());
            }
            confirm(cx, &format!("Push {branch} to origin"), yes)?;
            repo.push_upstream(&branch)?;
        }
        Err(e) => return Err(e.into()),
    }
    let body = json!({
        "source_branch": branch,
        "target_branch": target,
        "title": title,
        "remove_source_branch": true,
    });
    let created = act(
        cx,
        &r,
        "mr create",
        &branch,
        &format!("Create merge request {branch} → {target}: {title:?}"),
        yes,
        w::create_item(r.local.project_id, Noteable::MergeRequest, body),
        After::Nothing,
    )?;
    let iid = created
        .get("iid")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if iid > 0 {
        cx.block_on(crate::actions::refresh_item(
            &r.client,
            &r.local.store,
            r.local.project_id,
            Kind::Mr,
            iid,
        ))
        .ok();
        r.local.rematerialize()?;
    }
    let url = created
        .get("web_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    done(cx, format!("Created !{iid} {url}"), created)
}

fn checkout(cx: &CommandContext, iid: i64) -> Result<Exit> {
    let l = Local::open(cx)?;
    let repo = l.repo().ok_or_else(|| {
        ExitError::usage(
            "set the path of your local checkout first: `gled config set repo.path /path/to/repo`",
        )
    })?;
    let raw: Option<String> = l
        .store
        .connection()
        .query_row(
            "SELECT raw FROM merge_requests WHERE iid = ?1",
            [iid],
            |r| r.get(0),
        )
        .ok();
    let raw: Value = raw
        .and_then(|r| serde_json::from_str(&r).ok())
        .ok_or_else(|| {
            ExitError::new(
                Exit::Error,
                format!("!{iid} is not in the local database (run `gled pull`)"),
            )
        })?;
    let same_project = raw.get("source_project_id") == raw.get("target_project_id");
    let msg = if same_project {
        let branch = raw
            .get("source_branch")
            .and_then(Value::as_str)
            .unwrap_or_default();
        repo.checkout_branch(branch)?
    } else {
        repo.checkout_mr_ref(iid)?
    };
    done(cx, msg.clone(), json!({"iid": iid, "result": msg}))
}
