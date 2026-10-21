//! `gled sql`: read-only SQL over the workspace database (plan 0011).

use std::io::Read;

use anyhow::Result;
use clap::{Args, ValueEnum};

use super::Ctx;
use crate::exit::{Exit, ExitError};
use crate::report::{self, Table, schema};
use crate::store::Store;
use crate::workspace::{self, Kind, Workspace};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Table,
    Csv,
    Json,
}

#[derive(Debug, Args)]
pub struct SqlArgs {
    /// SQL query (`-` or omitted: read from stdin)
    pub query: Option<String>,
    /// Output format (--json implies json)
    #[arg(long, value_enum, default_value_t = Format::Table)]
    pub format: Format,
    /// List the documented views and their columns
    #[arg(long)]
    pub schema: bool,
}

/// Project workspaces to run against: the current one, or every child of a root (then
/// `true`: results get a `project` column).
pub fn targets(ctx: &Ctx) -> Result<(Vec<(String, Workspace)>, bool)> {
    let chain = ctx.require_chain()?;
    let ws = chain.current;
    if ws.kind == Kind::Project {
        let label = ws.store()?.meta_get("project_path")?.unwrap_or_default();
        return Ok((vec![(label, ws)], false));
    }
    let mut out = Vec::new();
    for p in ws.store()?.index_list()? {
        if let Ok(child) = workspace::open(&ws.root.join(&p.local_dir)) {
            out.push((p.path_with_namespace, child));
        }
    }
    if out.is_empty() {
        return Err(
            ExitError::usage("this root has no project workspaces yet; run `gled pull`").into(),
        );
    }
    Ok((out, true))
}

pub fn print(ctx: &Ctx, format: Format, tables: &[Table]) -> Result<()> {
    let format = if ctx.out.json { Format::Json } else { format };
    match format {
        Format::Table => ctx.out.text(&report::render_text(tables))?,
        Format::Csv => ctx.out.text(&report::render_csv(tables))?,
        Format::Json => ctx.out.json(&report::render_json(tables))?,
    }
    Ok(())
}

pub fn run(ctx: &Ctx, args: SqlArgs) -> Result<Exit> {
    let (targets, multi) = targets(ctx)?;
    if args.schema {
        let store = Store::open_read_only(&targets[0].1.db_path())?;
        let mut t = Table::new("", &["view", "column", "type", "description"]);
        for (view, doc) in schema::VIEWS {
            for (i, (c, ty)) in schema::columns(&store, view)?.into_iter().enumerate() {
                t.rows.push(vec![
                    (*view).into(),
                    c.into(),
                    ty.into(),
                    if i == 0 { (*doc).into() } else { "".into() },
                ]);
            }
        }
        print(ctx, args.format, &[t])?;
        return Ok(Exit::Ok);
    }
    let sql = match args.query.as_deref() {
        Some("-") | None => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s)?;
            s
        }
        Some(q) => q.to_string(),
    };
    if sql.trim().is_empty() {
        return Err(ExitError::usage("no query given (pass it as an argument or on stdin)").into());
    }
    let mut combined = Table::default();
    for (label, ws) in &targets {
        let store = Store::open_read_only(&ws.db_path())?;
        let t = report::query(&store, "", &sql, &[])
            .map_err(|e| ExitError::new(Exit::Error, format!("{label}: {e}")))?;
        if multi {
            combined.extend(t.with_leading("project", label));
        } else {
            combined = t;
        }
    }
    print(ctx, args.format, &[combined])?;
    Ok(Exit::Ok)
}
