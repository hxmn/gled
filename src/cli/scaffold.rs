//! `gled mr new` / `gled issue new`: scaffold a file that `gled push` will create (ADR-0007).

use std::path::PathBuf;

use anyhow::Result;
use serde_json::json;

use super::CommandContext;
use crate::doc::{self, Document, Kind};
use crate::exit::{Exit, ExitError};
use crate::files::write_atomic;
use crate::workspace::Kind as WsKind;

pub struct NewArgs {
    pub title: Option<String>,
    pub source: Option<String>,
    pub target: Option<String>,
}

pub fn run(cx: &CommandContext, kind: Kind, args: NewArgs) -> Result<Exit> {
    let chain = cx.require_chain()?;
    let ws = &chain.current;
    if ws.kind != WsKind::Project {
        return Err(ExitError::usage(format!(
            "{} is a {} workspace; run this inside a project workspace",
            ws.root.display(),
            ws.kind
        ))
        .into());
    }
    let default_branch = ws.store()?.project_raw()?.and_then(|p| {
        p.get("default_branch")
            .and_then(|b| b.as_str())
            .map(str::to_string)
    });
    let title = args.title.clone().unwrap_or_default();
    let d = match kind {
        Kind::Mr => Document {
            kind: Some(Kind::Mr),
            title: title.clone(),
            state: "opened".into(),
            source_branch: Some(args.source.clone().unwrap_or_default()),
            target_branch: args.target.clone().or(default_branch),
            remove_source_branch: true,
            description: "Describe the change.".into(),
            ..Default::default()
        },
        Kind::Issue => Document {
            kind: Some(Kind::Issue),
            title: title.clone(),
            state: "opened".into(),
            description: "Describe the problem or the task.".into(),
            ..Default::default()
        },
    };
    let dir = match kind {
        Kind::Mr => "mrs/new",
        Kind::Issue => "issues/new",
    };
    let stem = if title.trim().is_empty() {
        format!("new-{}", jiff::Timestamp::now().as_second())
    } else {
        doc::slug(&title)
    };
    let rel = PathBuf::from(dir).join(format!("{stem}.md"));
    let path = ws.root.join(&rel);
    if path.exists() {
        return Err(ExitError::usage(format!("{} already exists", rel.display())).into());
    }
    write_atomic(&path, &doc::render(&d))?;
    if cx.out.json {
        cx.out.json(&json!({"path": rel}))?;
    } else {
        let what = match kind {
            Kind::Mr => "merge request",
            Kind::Issue => "issue",
        };
        cx.out.text(&format!(
            "Created {}: fill in the {what}, then `gled push` creates it on GitLab",
            rel.display()
        ))?;
    }
    Ok(Exit::Ok)
}
