//! `gled restore`: discard local edits by re-rendering files from their base.

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;

use super::CommandContext;
use super::status::relative_path;
use crate::doc::{self, Document, lists};
use crate::exit::{Exit, ExitError};
use crate::files::{hash, write_atomic};
use crate::store::DocumentRow;

#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// Files to restore
    #[arg(required = true)]
    pub paths: Vec<PathBuf>,
}

/// The text gled last synced for a tracked file.
pub fn base_text(row: &DocumentRow) -> Option<String> {
    match row.kind.as_str() {
        "mr" | "issue" => serde_json::from_str::<Document>(&row.base)
            .ok()
            .map(|d| doc::render(&d)),
        "wiki" => serde_json::from_str::<serde_json::Value>(&row.base)
            .ok()?
            .get("content")?
            .as_str()
            .map(str::to_string),
        "labels" => serde_json::from_str::<Vec<lists::LabelEntry>>(&row.base)
            .ok()
            .map(|e| lists::render_labels(&e)),
        "milestones" => serde_json::from_str::<Vec<lists::MilestoneEntry>>(&row.base)
            .ok()
            .map(|e| lists::render_milestones(&e)),
        _ => None,
    }
}

pub fn run(cx: &CommandContext, args: RestoreArgs) -> Result<Exit> {
    let chain = cx.require_chain()?;
    let ws = chain.current.clone();
    let store = ws.store()?;
    let mut restored = Vec::new();
    for p in &args.paths {
        let (rel, abs) = relative_path(cx, &ws.root, p)
            .ok_or_else(|| ExitError::usage(format!("{} is outside the workspace", p.display())))?;
        let row = store.document_by_path(&rel)?.ok_or_else(|| {
            ExitError::usage(format!(
                "{rel} is not tracked by gled (a new file?); delete it instead"
            ))
        })?;
        let text = base_text(&row).ok_or_else(|| {
            anyhow::anyhow!("{rel}: the stored base is unreadable; run `gled pull --full`")
        })?;
        if let Ok(current) = std::fs::read_to_string(&abs)
            && current != text
        {
            crate::files::backup(&ws.root, &rel, &current)?;
        }
        write_atomic(&abs, &text)?;
        store.put_document(&DocumentRow {
            hash: hash(text.as_bytes()),
            ..row
        })?;
        restored.push(rel);
    }
    if cx.out.json {
        cx.out.json(&serde_json::json!({"restored": restored}))?;
    } else {
        for r in &restored {
            cx.out.text(&format!(
                "Restored {r} (previous content saved under .gled/backups/)"
            ))?;
        }
    }
    Ok(Exit::Ok)
}
