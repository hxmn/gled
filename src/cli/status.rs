//! `gled status`: local edits, conflicts, invalid files, and remote changes not yet pulled.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use clap::Args;
use serde::Serialize;

use super::Ctx;
use crate::auth;
use crate::config::Config;
use crate::exit::Exit;
use crate::session::{self, Target};
use crate::status::{self, Entry, RemoteStatus};
use crate::workspace::{self, Kind, Workspace};

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Do not contact GitLab (local changes only)
    #[arg(long)]
    pub offline: bool,

    /// Exit 1 if there are local changes, 5 if there are conflicts or invalid files
    #[arg(long)]
    pub exit_code: bool,
}

#[derive(Debug, Serialize)]
struct Section {
    project: String,
    dir: PathBuf,
    last_pull: Option<String>,
    local: Vec<Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote: Option<RemoteStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    remote_error: Option<String>,
}

pub fn run(ctx: &Ctx, args: StatusArgs) -> Result<Exit> {
    let chain = ctx.require_chain()?;
    let ws = chain.current.clone();
    let cfg = Config::load(Some(&chain))?;
    let target = chain
        .iter()
        .find_map(|w| Target::from_workspace(w).ok().flatten());
    let me = target
        .as_ref()
        .and_then(|t| session::username(&chain, &t.host));
    let client = if args.offline {
        None
    } else {
        target.as_ref().and_then(|t| {
            let cred = auth::resolve(Some(&chain), &t.host, |k| std::env::var(k).ok()).ok()??;
            let mut opts = session::client_options(&cfg, t, cred.token);
            opts.timeout = Duration::from_secs(15);
            opts.retry.max_attempts = 1;
            crate::api::Client::new(opts).ok()
        })
    };

    let mut workspaces: Vec<Workspace> = vec![ws.clone()];
    if ws.kind != Kind::Project {
        let store = ws.store()?;
        for p in store.index_list()? {
            if let Ok(child) = workspace::open(&ws.root.join(&p.local_dir)) {
                workspaces.push(child);
            }
        }
    }

    let mut sections = Vec::new();
    for w in &workspaces {
        sections.push(section(ctx, w, me.as_deref(), client.as_ref())?);
    }

    let any = |f: &dyn Fn(&Entry) -> bool| sections.iter().any(|s| s.local.iter().any(f));
    let blocked = any(&|e| e.code == 'C' || e.code == '!');
    let changed = any(&|_| true);

    if ctx.out.json {
        ctx.out.json(&sections)?;
    } else {
        ctx.out.text(&render(&sections, ws.kind != Kind::Project))?;
    }
    Ok(match (args.exit_code, blocked, changed) {
        (true, true, _) => Exit::Blocked,
        (true, false, true) => Exit::Error,
        _ => Exit::Ok,
    })
}

fn section(
    ctx: &Ctx,
    w: &Workspace,
    me: Option<&str>,
    client: Option<&crate::api::Client>,
) -> Result<Section> {
    let store = w.store()?;
    let project = store
        .meta_get("project_path")?
        .or(store.meta_get("group_path")?)
        .unwrap_or_else(|| w.root.display().to_string());
    let last_pull: Option<String> =
        store
            .conn()
            .query_row("SELECT MAX(last_sync_at) FROM sync_state", [], |r| r.get(0))?;
    let local = status::local_status(&w.root, &store, me)?;
    let (mut remote, mut remote_error) = (None, None);
    if let (Some(client), Some(pid)) = (
        client,
        store
            .meta_get("project_id")?
            .and_then(|p| p.parse::<u64>().ok()),
    ) {
        let (a, b, c) = (
            store.watermark("merge_requests")?,
            store.watermark("issues")?,
            store.watermark("pipelines")?,
        );
        if a.is_none() && b.is_none() {
            remote_error = Some("never pulled; run `gled pull`".into());
        } else {
            let known = status::Known::load(&store)?;
            match ctx.block_on(status::remote_status(client, pid, a, b, c, &known)) {
                Ok(r) => remote = Some(r),
                Err(e) => remote_error = Some(format!("unavailable ({e})")),
            }
        }
    }
    Ok(Section {
        project,
        dir: w.root.clone(),
        last_pull,
        local,
        remote,
        remote_error,
    })
}

fn remote_line(r: &RemoteStatus) -> String {
    if r.is_empty() {
        return "Remote: up to date with the last pull".into();
    }
    let mut parts = Vec::new();
    let plus = if r.capped { "+" } else { "" };
    for (n, one, many) in [
        (r.merge_requests, "merge request", "merge requests"),
        (r.issues, "issue", "issues"),
        (r.pipelines, "pipeline", "pipelines"),
    ] {
        if n > 0 {
            parts.push(format!("{n}{plus} {}", if n == 1 { one } else { many }));
        }
    }
    let mut s = String::from("Remote: ");
    if !parts.is_empty() {
        s.push_str(&format!("{} updated", parts.join(", ")));
    }
    if r.comments > 0 {
        if !parts.is_empty() {
            s.push_str(", ");
        }
        s.push_str(&format!(
            "{} new comment{}",
            r.comments,
            if r.comments == 1 { "" } else { "s" }
        ));
    }
    s.push_str(" since the last pull; run `gled pull`");
    s
}

fn render(sections: &[Section], multi: bool) -> String {
    let mut out = Vec::new();
    for s in sections {
        if multi
            && s.local.is_empty()
            && s.remote.as_ref().is_none_or(RemoteStatus::is_empty)
            && s.remote_error.is_none()
        {
            continue;
        }
        let when = s
            .last_pull
            .as_deref()
            .map(|t| format!("last pull {} UTC", crate::doc::build::short_time(t)))
            .unwrap_or_else(|| "never pulled".into());
        out.push(format!("{} ({when})", s.project));
        if s.local.is_empty() {
            out.push("  no local changes".into());
        } else {
            let width = s.local.iter().map(|e| e.path.len()).max().unwrap_or(0);
            for e in &s.local {
                out.push(format!("  {}  {:<width$}  {}", e.code, e.path, e.summary));
            }
        }
        match (&s.remote, &s.remote_error) {
            (Some(r), _) => out.push(format!("  {}", remote_line(r))),
            (None, Some(e)) => out.push(format!("  Remote: {e}")),
            _ => {}
        }
    }
    if out.is_empty() {
        out.push("Everything is clean and up to date.".into());
    }
    let mut text = out.join("\n");
    if sections
        .iter()
        .any(|s| s.local.iter().any(|e| e.code == 'C'))
    {
        text.push_str("\n\nC = conflict: edit the file to resolve it (remove the `conflicts:` block or the <<<<<<< markers).");
    }
    text
}

/// Resolve a user-supplied path to `(workspace-relative path, absolute path)`.
pub fn workspace_rel(ctx: &Ctx, root: &Path, p: &Path) -> Option<(String, PathBuf)> {
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        ctx.cwd.join(p)
    };
    let abs = normalize(&abs);
    let rel = abs
        .strip_prefix(root)
        .ok()?
        .to_string_lossy()
        .replace('\\', "/");
    Some((rel, abs))
}

fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
