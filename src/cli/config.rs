//! `gled config`: inspect and change configuration.

use anyhow::{Context as _, Result};
use clap::Subcommand;
use serde_json::json;

use super::CommandContext;
use crate::config::global::GlobalFile;
use crate::config::registry::{self, Scope};
use crate::config::{Config, Source, validate_for_set};
use crate::exit::{Exit, ExitError};
use crate::output::table;
use crate::workspace::Kind;

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Show configured values (with --all: every key, including defaults)
    List {
        /// Include keys that are not set anywhere
        #[arg(long)]
        all: bool,
    },
    /// Print the effective value of KEY
    Get { key: String },
    /// Set KEY to VALUE in the current workspace (or globally)
    Set {
        key: String,
        value: String,
        /// Write to the global config file instead of the workspace
        #[arg(long)]
        global: bool,
    },
    /// Remove KEY from the current workspace (or the global file)
    Unset {
        key: String,
        /// Remove from the global config file instead of the workspace
        #[arg(long)]
        global: bool,
    },
}

pub fn run(cx: &CommandContext, command: ConfigCommand) -> Result<Exit> {
    match command {
        ConfigCommand::List { all } => list(cx, all),
        ConfigCommand::Get { key } => get(cx, &key),
        ConfigCommand::Set { key, value, global } => set(cx, &key, &value, global),
        ConfigCommand::Unset { key, global } => unset(cx, &key, global),
    }
}

fn load(cx: &CommandContext) -> Result<Config> {
    let chain = cx.chain()?;
    Ok(Config::load(chain.as_ref())?)
}

fn list(cx: &CommandContext, all: bool) -> Result<Exit> {
    let cfg = load(cx)?;
    let rows: Vec<_> = cfg
        .all()
        .filter(|r| all || r.source != Source::Default)
        .collect();
    if cx.out.json {
        cx.out.json(&rows)?;
        return Ok(Exit::Ok);
    }
    if rows.is_empty() {
        cx.out
            .text("No values set; everything uses defaults (see `gled config list --all`).")?;
        return Ok(Exit::Ok);
    }
    let body: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                r.key.to_string(),
                r.value.clone().unwrap_or_else(|| "(unset)".into()),
                r.source.to_string(),
            ]
        })
        .collect();
    cx.out.text(&table(&["KEY", "VALUE", "SOURCE"], &body))?;
    Ok(Exit::Ok)
}

fn unknown_key(key: &str) -> ExitError {
    let msg = match registry::suggest(key) {
        Some(s) => format!("unknown config key {key:?}; did you mean {s:?}?"),
        None => format!("unknown config key {key:?}; see `gled config list --all`"),
    };
    ExitError::usage(msg)
}

fn get(cx: &CommandContext, key: &str) -> Result<Exit> {
    if registry::get(key).is_none() {
        return Err(unknown_key(key).into());
    }
    let cfg = load(cx)?;
    let r = cfg.get(key).expect("registered keys are always resolved");
    if cx.out.json {
        cx.out.json(r)?;
        return Ok(Exit::Ok);
    }
    match &r.value {
        Some(v) => {
            cx.out.text(v)?;
            Ok(Exit::Ok)
        }
        None => Err(ExitError::new(Exit::Error, format!("{key} is not set")).into()),
    }
}

fn set(cx: &CommandContext, key: &str, raw: &str, global: bool) -> Result<Exit> {
    let (def, value) = validate_for_set(key, raw, &cx.current_dir).map_err(ExitError::usage)?;
    let target = if global {
        if def.scope == Scope::Project {
            return Err(ExitError::usage(format!(
                "{key} can only be set in a project workspace, not globally"
            ))
            .into());
        }
        let mut file = GlobalFile::load_default()?;
        file.set(key, &value, def.value_type);
        file.save()?;
        file.path.display().to_string()
    } else {
        let chain = cx.require_chain()?;
        let ws = &chain.current;
        if def.scope == Scope::Project && ws.kind != Kind::Project {
            return Err(ExitError::usage(format!(
                "{key} can only be set in a project workspace; {} is a {} workspace",
                ws.root.display(),
                ws.kind
            ))
            .into());
        }
        ws.store()?
            .set_config(key, &value)
            .with_context(|| format!("cannot save {key}"))?;
        ws.root.display().to_string()
    };
    if def.name == "fetch.ci_variable_values" && value == "true" {
        tracing::warn!(
            "CI/CD variable values often contain secrets; they will be stored in plain text in the workspace database"
        );
    }
    if def.name == "tls.insecure" && value == "true" {
        tracing::warn!("TLS certificate verification is now disabled for this scope");
    }
    if cx.out.json {
        cx.out
            .json(&json!({"key": key, "value": value, "target": target}))?;
    } else {
        cx.out.text(&format!("{key} = {value}  ({target})"))?;
    }
    Ok(Exit::Ok)
}

fn unset(cx: &CommandContext, key: &str, global: bool) -> Result<Exit> {
    if registry::get(key).is_none() {
        return Err(unknown_key(key).into());
    }
    let (removed, target) = if global {
        let mut file = GlobalFile::load_default()?;
        let removed = file.unset(key);
        if removed {
            file.save()?;
        }
        (removed, file.path.display().to_string())
    } else {
        let chain = cx.require_chain()?;
        let removed = chain.current.store()?.unset_config(key)?;
        (removed, chain.current.root.display().to_string())
    };
    if cx.out.json {
        cx.out
            .json(&json!({"key": key, "removed": removed, "target": target}))?;
    } else if removed {
        cx.out.text(&format!("Removed {key} ({target})"))?;
    } else {
        cx.out.text(&format!("{key} was not set ({target})"))?;
    }
    Ok(Exit::Ok)
}
