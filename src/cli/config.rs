//! `gled config`: inspect and change configuration.

use anyhow::{Context as _, Result};
use clap::Subcommand;
use serde_json::json;

use super::Ctx;
use crate::config::global::GlobalFile;
use crate::config::registry::{self, Scope};
use crate::config::{Config, Source, validate_for_set};
use crate::exit::{Exit, ExitError};
use crate::output::table;
use crate::workspace::Kind;

#[derive(Debug, Subcommand)]
pub enum ConfigCmd {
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

pub fn run(ctx: &Ctx, cmd: ConfigCmd) -> Result<Exit> {
    match cmd {
        ConfigCmd::List { all } => list(ctx, all),
        ConfigCmd::Get { key } => get(ctx, &key),
        ConfigCmd::Set { key, value, global } => set(ctx, &key, &value, global),
        ConfigCmd::Unset { key, global } => unset(ctx, &key, global),
    }
}

fn load(ctx: &Ctx) -> Result<Config> {
    let chain = ctx.chain()?;
    Ok(Config::load(chain.as_ref())?)
}

fn list(ctx: &Ctx, all: bool) -> Result<Exit> {
    let cfg = load(ctx)?;
    let rows: Vec<_> = cfg
        .all()
        .filter(|r| all || r.source != Source::Default)
        .collect();
    if ctx.out.json {
        ctx.out.json(&rows)?;
        return Ok(Exit::Ok);
    }
    if rows.is_empty() {
        ctx.out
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
    ctx.out.text(&table(&["KEY", "VALUE", "SOURCE"], &body))?;
    Ok(Exit::Ok)
}

fn unknown_key(key: &str) -> ExitError {
    let msg = match registry::suggest(key) {
        Some(s) => format!("unknown config key {key:?}; did you mean {s:?}?"),
        None => format!("unknown config key {key:?}; see `gled config list --all`"),
    };
    ExitError::usage(msg)
}

fn get(ctx: &Ctx, key: &str) -> Result<Exit> {
    if registry::get(key).is_none() {
        return Err(unknown_key(key).into());
    }
    let cfg = load(ctx)?;
    let r = cfg.get(key).expect("registered keys are always resolved");
    if ctx.out.json {
        ctx.out.json(r)?;
        return Ok(Exit::Ok);
    }
    match &r.value {
        Some(v) => {
            ctx.out.text(v)?;
            Ok(Exit::Ok)
        }
        None => Err(ExitError::new(Exit::Error, format!("{key} is not set")).into()),
    }
}

fn set(ctx: &Ctx, key: &str, raw: &str, global: bool) -> Result<Exit> {
    let (def, value) = validate_for_set(key, raw, &ctx.cwd).map_err(ExitError::usage)?;
    let target = if global {
        if def.scope == Scope::Project {
            return Err(ExitError::usage(format!(
                "{key} can only be set in a project workspace, not globally"
            ))
            .into());
        }
        let mut file = GlobalFile::load_default()?;
        file.set(key, &value, def.ty);
        file.save()?;
        file.path.display().to_string()
    } else {
        let chain = ctx.require_chain()?;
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
            .config_set(key, &value)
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
    if ctx.out.json {
        ctx.out
            .json(&json!({"key": key, "value": value, "target": target}))?;
    } else {
        ctx.out.text(&format!("{key} = {value}  ({target})"))?;
    }
    Ok(Exit::Ok)
}

fn unset(ctx: &Ctx, key: &str, global: bool) -> Result<Exit> {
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
        let chain = ctx.require_chain()?;
        let removed = chain.current.store()?.config_unset(key)?;
        (removed, chain.current.root.display().to_string())
    };
    if ctx.out.json {
        ctx.out
            .json(&json!({"key": key, "removed": removed, "target": target}))?;
    } else if removed {
        ctx.out.text(&format!("Removed {key} ({target})"))?;
    } else {
        ctx.out.text(&format!("{key} was not set ({target})"))?;
    }
    Ok(Exit::Ok)
}
