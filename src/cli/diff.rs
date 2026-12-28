//! `gled diff`: field-level changes of local files against their base.

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use serde::Serialize;

use super::CommandContext;
use super::status::relative_path;
use crate::changes::{Change, ListChange};
use crate::exit::{Exit, ExitError};
use crate::session::{self, Target};
use crate::status::{self, Entry};

#[derive(Debug, Args)]
pub struct DiffArgs {
    /// Files to show (default: every changed file)
    pub paths: Vec<PathBuf>,
}

#[derive(Serialize)]
struct DiffOutput<'a> {
    path: &'a str,
    code: char,
    summary: &'a str,
    changes: &'a [Change],
    list_changes: &'a [ListChange],
    #[serde(skip_serializing_if = "Option::is_none")]
    patch: Option<String>,
}

fn patch(from: &str, to: &str) -> String {
    let nl = |s: &str| {
        if s.is_empty() || s.ends_with('\n') {
            s.to_string()
        } else {
            format!("{s}\n")
        }
    };
    let (a, b) = (nl(from), nl(to));
    diffy::create_patch(&a, &b).to_string()
}

fn indent(text: &str) -> String {
    text.lines()
        .map(|l| format!("    | {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn run(cx: &CommandContext, args: DiffArgs) -> Result<Exit> {
    let chain = cx.require_chain()?;
    let ws = chain.current.clone();
    let store = ws.store()?;
    let me = chain
        .iter()
        .find_map(|w| Target::from_workspace(w).ok().flatten())
        .and_then(|t| session::username(&chain, &t.host));
    let all = status::local_status(&ws.root, &store, me.as_deref())?;
    let entries: Vec<&Entry> = if args.paths.is_empty() {
        all.iter().collect()
    } else {
        let mut v = Vec::new();
        for p in &args.paths {
            let (rel, _) = relative_path(cx, &ws.root, p).ok_or_else(|| {
                ExitError::usage(format!("{} is outside the workspace", p.display()))
            })?;
            match all.iter().find(|e| e.path == rel) {
                Some(e) => v.push(e),
                None => eprintln!("{rel}: no changes"),
            }
        }
        v
    };

    let mut outs = Vec::new();
    let mut text = Vec::new();
    for e in entries {
        let mut wiki_patch = None;
        if e.kind == "wiki"
            && e.code != 'A'
            && e.code != 'D'
            && let Some(row) = store.document_by_path(&e.path)?
        {
            let base: serde_json::Value = serde_json::from_str(&row.base).unwrap_or_default();
            let current = std::fs::read_to_string(ws.root.join(&e.path)).unwrap_or_default();
            wiki_patch = Some(patch(base["content"].as_str().unwrap_or(""), &current));
        }
        text.push(format!("{} {}  ({})", e.code, e.path, e.summary));
        for c in &e.changes {
            text.push(match c {
                Change::Field { field, from, to } => format!("  {field}: {from} → {to}"),
                Change::Set {
                    field,
                    added,
                    removed,
                } => {
                    let items: Vec<String> = added
                        .iter()
                        .map(|a| format!("+{a}"))
                        .chain(removed.iter().map(|r| format!("-{r}")))
                        .collect();
                    format!("  {field}: {}", items.join(" "))
                }
                Change::Description { from, to } => {
                    format!("  description:\n{}", indent(&patch(from, to)))
                }
                Change::Reply { thread, text } => format!(
                    "  reply to thread {}:\n{}",
                    &thread[..thread.len().min(8)],
                    indent(text)
                ),
                Change::Resolve { thread, resolved } => format!(
                    "  {} thread {}",
                    if *resolved { "resolve" } else { "unresolve" },
                    &thread[..thread.len().min(8)]
                ),
                Change::EditNote {
                    note,
                    author,
                    own,
                    from,
                    to,
                    ..
                } => format!(
                    "  edit comment {note} by @{author}{}:\n{}",
                    if *own {
                        ""
                    } else {
                        " (not yours: ignored on push)"
                    },
                    indent(&patch(from, to))
                ),
                Change::NewComment { text } => format!("  new comment:\n{}", indent(text)),
                Change::MetaEdited => "  meta: edited (read-only; ignored)".into(),
            });
        }
        for c in &e.list_changes {
            text.push(match c {
                ListChange::Create { name, .. } => format!("  + {name}"),
                ListChange::Update {
                    id, name, fields, ..
                } => format!("  ~ {name} (id {id}): {}", fields.join(", ")),
                ListChange::Delete { id, name } => format!("  - {name} (id {id})"),
            });
        }
        if let Some(p) = &wiki_patch {
            text.push(indent(p));
        }
        outs.push(DiffOutput {
            path: &e.path,
            code: e.code,
            summary: &e.summary,
            changes: &e.changes,
            list_changes: &e.list_changes,
            patch: wiki_patch,
        });
    }
    if cx.out.json {
        cx.out.json(&outs)?;
    } else if text.is_empty() {
        cx.out.text("No local changes.")?;
    } else {
        cx.out.text(&text.join("\n"))?;
    }
    Ok(Exit::Ok)
}
