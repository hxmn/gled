//! `gled mr`: merge request commands (plan 0012).

use anyhow::Result;
use clap::Subcommand;
use serde_json::{Value, json};

use super::Ctx;
use super::project::{After, Local, Remote, act, confirm};
use super::scaffold::{self, NewArgs};
use crate::api::endpoints::actions as a;
use crate::api::endpoints::write::{self as w, Noteable};
use crate::doc::{self, Kind, build};
use crate::exit::{Exit, ExitError};
use crate::report::{Table, query, render_text};

#[derive(Debug, Subcommand)]
pub enum MrCmd {
    /// List merge requests from the local database
    List {
        /// opened, closed, merged or all
        #[arg(long, default_value = "opened")]
        state: String,
        #[arg(long)]
        author: Option<String>,
        #[arg(long)]
        reviewer: Option<String>,
        #[arg(long)]
        label: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: i64,
    },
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
        .conn()
        .query_row(
            "SELECT sha FROM merge_requests WHERE iid = ?1",
            [iid],
            |r| r.get(0),
        )
        .ok()
        .flatten()
}

fn done(ctx: &Ctx, text: String, body: Value) -> Result<Exit> {
    if ctx.out.json {
        ctx.out.json(&body)?;
    } else {
        ctx.out.text(&text)?;
    }
    Ok(Exit::Ok)
}

pub fn run(ctx: &Ctx, cmd: MrCmd) -> Result<Exit> {
    match cmd {
        MrCmd::List {
            state,
            author,
            reviewer,
            label,
            limit,
        } => list(ctx, &state, author, reviewer, label, limit),
        MrCmd::View { iid } => view(ctx, iid),
        MrCmd::New {
            title,
            source,
            target,
        } => scaffold::run(
            ctx,
            Kind::Mr,
            NewArgs {
                title,
                source,
                target,
            },
        ),
        MrCmd::Create {
            title,
            target,
            draft,
            push,
            yes,
        } => create(ctx, title, target, draft, push, yes),
        MrCmd::Checkout { iid } => checkout(ctx, iid),
        MrCmd::Approve { iid, sha, yes } => {
            let r = Remote::open(ctx)?;
            let sha = sha.or_else(|| head_sha(&r.local, iid));
            let body = act(
                ctx,
                &r,
                "mr approve",
                &format!("!{iid}"),
                &format!("Approve !{iid}"),
                yes,
                a::approve(r.local.pid, iid, sha.as_deref()),
                After::Item(Kind::Mr, iid),
            )?;
            done(ctx, format!("Approved !{iid}"), body)
        }
        MrCmd::Unapprove { iid, yes } => {
            let r = Remote::open(ctx)?;
            let body = act(
                ctx,
                &r,
                "mr unapprove",
                &format!("!{iid}"),
                &format!("Remove your approval of !{iid}"),
                yes,
                a::unapprove(r.local.pid, iid),
                After::Item(Kind::Mr, iid),
            )?;
            done(ctx, format!("Unapproved !{iid}"), body)
        }
        MrCmd::Merge {
            iid,
            squash,
            remove_source_branch,
            auto,
            sha,
            yes,
        } => {
            let r = Remote::open(ctx)?;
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
                ctx,
                &r,
                "mr merge",
                &format!("!{iid}"),
                &what,
                yes,
                w::merge(r.local.pid, iid, params),
                After::Item(Kind::Mr, iid),
            )?;
            let state = body.get("state").and_then(Value::as_str).unwrap_or("");
            done(
                ctx,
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
        MrCmd::Rebase { iid, yes } => {
            let r = Remote::open(ctx)?;
            let body = act(
                ctx,
                &r,
                "mr rebase",
                &format!("!{iid}"),
                &format!("Rebase !{iid}"),
                yes,
                a::rebase(r.local.pid, iid),
                After::Item(Kind::Mr, iid),
            )?;
            done(ctx, format!("Rebase of !{iid} started"), body)
        }
        MrCmd::Comment { iid, message, yes } => {
            let r = Remote::open(ctx)?;
            let body = act(
                ctx,
                &r,
                "mr comment",
                &format!("!{iid}"),
                &format!("Comment on !{iid}"),
                yes,
                w::create_note(r.local.pid, Noteable::MergeRequest, iid, &message),
                After::Item(Kind::Mr, iid),
            )?;
            done(ctx, format!("Commented on !{iid}"), body)
        }
        MrCmd::Close { iid, yes } => state_event(ctx, iid, "close", yes),
        MrCmd::Reopen { iid, yes } => state_event(ctx, iid, "reopen", yes),
    }
}

fn state_event(ctx: &Ctx, iid: i64, ev: &str, yes: bool) -> Result<Exit> {
    let r = Remote::open(ctx)?;
    let verb = if ev == "close" { "Close" } else { "Reopen" };
    let body = act(
        ctx,
        &r,
        &format!("mr {ev}"),
        &format!("!{iid}"),
        &format!("{verb} !{iid}"),
        yes,
        w::update_item(
            r.local.pid,
            Noteable::MergeRequest,
            iid,
            json!({"state_event": ev}),
        ),
        After::Item(Kind::Mr, iid),
    )?;
    done(
        ctx,
        format!(
            "{}: {}",
            format_args!("!{iid}"),
            body.get("state").and_then(Value::as_str).unwrap_or(ev)
        ),
        body,
    )
}

fn list(
    ctx: &Ctx,
    state: &str,
    author: Option<String>,
    reviewer: Option<String>,
    label: Option<String>,
    limit: i64,
) -> Result<Exit> {
    let l = Local::open(ctx)?;
    let state = if state == "all" {
        String::new()
    } else {
        state.to_string()
    };
    let (author, reviewer, label) = (
        author.unwrap_or_default(),
        reviewer.unwrap_or_default(),
        label.unwrap_or_default(),
    );
    let mut t = query(
        &l.store,
        "",
        "SELECT iid, state, draft, title, author, source_branch, target_branch, labels, reviewers, updated_at
         FROM v_merge_requests
         WHERE (?1 = '' OR state = ?1)
           AND (?2 = '' OR author = ?2)
           AND (?3 = '' OR ',' || COALESCE(reviewers, '') || ',' LIKE '%,' || ?3 || ',%')
           AND (?4 = '' OR ',' || COALESCE(labels, '') || ',' LIKE '%,' || ?4 || ',%')
         ORDER BY updated_at DESC LIMIT ?5",
        &[&state, &author, &reviewer, &label, &limit],
    )?;
    if let Some(repo) = l.repo() {
        let branches = repo.local_branches().unwrap_or_default();
        t.columns.push("local".into());
        for row in &mut t.rows {
            let b = row[5].as_str().unwrap_or_default();
            row.push(Value::from(if branches.iter().any(|x| x == b) {
                "yes"
            } else {
                ""
            }));
        }
    }
    if ctx.out.json {
        ctx.out.json(&crate::report::render_json(&[t]))?;
        return Ok(Exit::Ok);
    }
    if t.rows.is_empty() {
        ctx.out.text("No merge requests match.")?;
        return Ok(Exit::Ok);
    }
    let mut show = Table::new(
        "",
        &["IID", "STATE", "TITLE", "AUTHOR", "BRANCH", "UPDATED"],
    );
    let local = t.columns.last().is_some_and(|c| c == "local");
    if local {
        show.columns.push("LOCAL".into());
    }
    for r in &t.rows {
        let draft = r[2].as_i64() == Some(1);
        let raw_title = r[3].as_str().unwrap_or_default();
        let title = if draft {
            format!("Draft: {}", doc::strip_draft_prefix(raw_title))
        } else {
            raw_title.to_string()
        };
        let mut row = vec![
            json!(format!("!{}", r[0])),
            r[1].clone(),
            json!(title.chars().take(60).collect::<String>()),
            r[4].clone(),
            json!(format!(
                "{} → {}",
                r[5].as_str().unwrap_or(""),
                r[6].as_str().unwrap_or("")
            )),
            json!(build::short_time(r[9].as_str().unwrap_or(""))),
        ];
        if local {
            row.push(r[10].clone());
        }
        show.rows.push(row);
    }
    ctx.out.text(&render_text(&[show]))?;
    Ok(Exit::Ok)
}

fn view(ctx: &Ctx, iid: i64) -> Result<Exit> {
    let l = Local::open(ctx)?;
    let d = build::mr_document(&l.store, iid, l.build_options())?.ok_or_else(|| {
        ExitError::new(
            Exit::Error,
            format!("!{iid} is not in the local database (run `gled pull`)"),
        )
    })?;
    let path = l.store.doc_get("mr", &iid.to_string())?.map(|r| r.path);
    if ctx.out.json {
        ctx.out.json(&json!({"document": d, "path": path}))?;
        return Ok(Exit::Ok);
    }
    ctx.out.text(&render_view(&d, path.as_deref(), "!"))?;
    Ok(Exit::Ok)
}

/// Human summary of an MR/issue document (shared with `gled issue view`).
pub fn render_view(d: &doc::Document, path: Option<&str>, sigil: &str) -> String {
    let m = d.meta.clone().unwrap_or_default();
    let s = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out = vec![format!(
        "{sigil}{} {}{}  [{}]",
        d.iid.unwrap_or_default(),
        if d.draft { "Draft: " } else { "" },
        d.title,
        d.state
    )];
    let mut line = format!("author: {}", s("author"));
    if d.kind() == Kind::Mr {
        line.push_str(&format!(
            " · {} → {}",
            s("source_branch"),
            d.target_branch.clone().unwrap_or_default()
        ));
    }
    if let Some(ms) = &d.milestone {
        line.push_str(&format!(" · milestone {ms}"));
    }
    out.push(line);
    let mut people = Vec::new();
    if !d.labels.is_empty() {
        people.push(format!("labels: {}", d.labels.join(", ")));
    }
    if !d.assignees.is_empty() {
        people.push(format!("assignees: {}", d.assignees.join(", ")));
    }
    if !d.reviewers.is_empty() {
        people.push(format!("reviewers: {}", d.reviewers.join(", ")));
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
    if !d.description.is_empty() {
        out.push(String::new());
        out.push(d.description.clone());
    }
    let unresolved = d
        .threads
        .iter()
        .filter(|t| t.resolvable && !t.resolved)
        .count();
    let notes: usize = d.threads.iter().map(|t| t.notes.len()).sum();
    out.push(String::new());
    out.push(format!(
        "{} thread(s) ({unresolved} unresolved), {notes} comment(s){}",
        d.threads.len(),
        path.map(|p| format!(" · file: {p}")).unwrap_or_default()
    ));
    out.join("\n")
}

fn create(
    ctx: &Ctx,
    title: Option<String>,
    target: Option<String>,
    draft: bool,
    push: bool,
    yes: bool,
) -> Result<Exit> {
    let r = Remote::open(ctx)?;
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
    match ctx.block_on(r.client.send(&a::branch(r.local.pid, &branch))) {
        Ok(_) => {}
        Err(e) if e.is_not_found() => {
            if !push {
                return Err(ExitError::usage(format!(
                    "branch {branch} is not on GitLab; push it, or pass --push"
                ))
                .into());
            }
            confirm(ctx, &format!("Push {branch} to origin"), yes)?;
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
        ctx,
        &r,
        "mr create",
        &branch,
        &format!("Create merge request {branch} → {target}: {title:?}"),
        yes,
        w::create_item(r.local.pid, Noteable::MergeRequest, body),
        After::Nothing,
    )?;
    let iid = created
        .get("iid")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    if iid > 0 {
        ctx.block_on(crate::actions::refresh_item(
            &r.client,
            &r.local.store,
            r.local.pid,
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
    done(ctx, format!("Created !{iid} {url}"), created)
}

fn checkout(ctx: &Ctx, iid: i64) -> Result<Exit> {
    let l = Local::open(ctx)?;
    let repo = l.repo().ok_or_else(|| {
        ExitError::usage(
            "set the path of your local checkout first: `gled config set repo.path /path/to/repo`",
        )
    })?;
    let raw: Option<String> = l
        .store
        .conn()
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
    done(ctx, msg.clone(), json!({"iid": iid, "result": msg}))
}
