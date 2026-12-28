//! `gled list` / `gled ls`: list any mirrored resource (ADR-0017, PLAN-0016).

use anyhow::Result;
use clap::Args;
use serde_json::Value;

use super::CommandContext;
use super::sql::{self, Format};
use crate::auth;
use crate::config::Config;
use crate::config::registry::{parse_duration, parse_size};
use crate::exit::{Exit, ExitError};
use crate::list::{self, Filters, Query, Resource, remote};
use crate::report::{Table, query};
use crate::session;
use crate::store::Store;
use crate::workspace::{self, Kind, Workspace};

#[derive(Debug, Args)]
pub struct ListArgs {
    /// What to list (omit it to see every resource with its row count)
    #[arg(value_enum)]
    pub resource: Option<Resource>,
    #[command(flatten)]
    pub options: ListOptions,
}

/// Filters, sorting and output for one resource (shared with `mr|issue|pipeline list`).
#[derive(Debug, Clone, Args)]
pub struct ListOptions {
    /// State: opened, closed, merged, locked, active, … or `all` (MRs/issues default: opened)
    #[arg(long, help_heading = "Filters")]
    pub state: Option<String>,
    /// Status (comma-separated), e.g. failed,canceled
    #[arg(long, value_delimiter = ',', help_heading = "Filters")]
    pub status: Vec<String>,
    /// Author or triggering user
    #[arg(long, help_heading = "Filters")]
    pub author: Option<String>,
    /// Assigned to this user
    #[arg(long, help_heading = "Filters")]
    pub assignee: Option<String>,
    /// Review requested from this user
    #[arg(long, help_heading = "Filters")]
    pub reviewer: Option<String>,
    /// Has this label (repeatable: all must match)
    #[arg(long, help_heading = "Filters")]
    pub label: Vec<String>,
    /// Ref (branch or tag), glob allowed: main, release/*
    #[arg(long = "ref", value_name = "GLOB", help_heading = "Filters")]
    pub git_ref: Option<String>,
    /// Name or title contains this text (or matches a glob with * ? [ ])
    #[arg(long, value_name = "TEXT", help_heading = "Filters")]
    pub name: Option<String>,
    /// Newer than this duration (on the resource's time column), e.g. 7d
    #[arg(long, value_name = "DURATION", help_heading = "Filters")]
    pub since: Option<String>,
    /// Older than this duration, e.g. 30d
    #[arg(long, value_name = "DURATION", help_heading = "Filters")]
    pub older_than: Option<String>,
    /// Larger than this size, e.g. 10MiB
    #[arg(long, value_name = "SIZE", help_heading = "Filters")]
    pub larger_than: Option<String>,
    /// Smaller than this size
    #[arg(long, value_name = "SIZE", help_heading = "Filters")]
    pub smaller_than: Option<String>,
    /// Any column: 'COLUMN OP VALUE' with = != > >= < <= ~ (glob) !~ (repeatable: all must match)
    #[arg(long = "where", value_name = "EXPR", help_heading = "Filters")]
    pub wheres: Vec<String>,

    /// Sort keys: COLUMN[:asc|desc],… (default depends on the resource)
    #[arg(long, value_name = "KEYS", help_heading = "Sorting")]
    pub sort: Option<String>,
    /// Reverse the final order
    #[arg(long, help_heading = "Sorting")]
    pub reverse: bool,
    /// Show at most N rows (0: all)
    #[arg(long, value_name = "N", default_value_t = 50, help_heading = "Sorting")]
    pub limit: usize,
    /// Show all rows
    #[arg(long, help_heading = "Sorting")]
    pub all: bool,

    /// Columns to show: a,b,c, or +a,+b to add to the defaults
    #[arg(long, value_name = "COLUMNS", help_heading = "Output")]
    pub columns: Option<String>,
    /// Output format (--json implies json)
    #[arg(long, value_enum, default_value_t = Format::Table, help_heading = "Output")]
    pub format: Format,

    /// Query GitLab live instead of the local database (read-only; nothing is stored)
    #[arg(long, help_heading = "Source")]
    pub remote: bool,
    /// With --remote: fetch at most this many objects per project (newest first)
    #[arg(
        long,
        value_name = "N",
        default_value_t = 1000,
        help_heading = "Source"
    )]
    pub remote_max: usize,
}

fn cutoff(flag: &str, since: &Option<String>) -> Result<Option<jiff::Timestamp>> {
    let Some(s) = since else { return Ok(None) };
    let d = parse_duration(s).map_err(|e| ExitError::usage(format!("--{flag}: {e}")))?;
    let d = jiff::SignedDuration::try_from(d)
        .map_err(|e| ExitError::usage(format!("--{flag}: {e}")))?;
    Ok(Some(
        jiff::Timestamp::now()
            .checked_sub(d)
            .map_err(|e| ExitError::usage(format!("--{flag}: {e}")))?,
    ))
}

fn size(flag: &str, size: &Option<String>) -> Result<Option<u64>> {
    size.as_deref()
        .map(|s| parse_size(s).map_err(|e| ExitError::usage(format!("--{flag}: {e}")).into()))
        .transpose()
}

impl ListOptions {
    fn query(&self) -> Result<Query> {
        Ok(Query {
            filters: Filters {
                state: self.state.clone(),
                status: self
                    .status
                    .iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect(),
                author: self.author.clone(),
                assignee: self.assignee.clone(),
                reviewer: self.reviewer.clone(),
                labels: self.label.clone(),
                git_ref: self.git_ref.clone(),
                name: self.name.clone(),
                since: cutoff("since", &self.since)?,
                older_than: cutoff("older-than", &self.older_than)?,
                larger_than: size("larger-than", &self.larger_than)?,
                smaller_than: size("smaller-than", &self.smaller_than)?,
                wheres: self.wheres.clone(),
            },
            sort: self.sort.clone(),
            reverse: self.reverse,
            limit: (!self.all && self.limit > 0).then_some(self.limit),
        })
    }
}

pub fn run(cx: &CommandContext, args: ListArgs) -> Result<Exit> {
    match args.resource {
        Some(res) => run_resource(cx, res, args.options),
        None => overview(cx, &args.options),
    }
}

fn sources(cx: &CommandContext, resource: Resource) -> Result<(Vec<(String, Workspace)>, bool)> {
    if resource.per_project() {
        return sql::targets(cx);
    }
    let ws = cx.require_chain()?.current;
    Ok((vec![(String::new(), ws)], false))
}

fn local_table(resource: Resource, workspace: &Workspace) -> Result<Table> {
    let store = Store::open_read_only(&workspace.db_path())?;
    let sql = if resource == Resource::Projects && workspace.kind == Kind::Project {
        list::PROJECT_SELF_SQL
    } else {
        resource.spec().sql
    };
    Ok(query(&store, "", sql, &[])?)
}

fn overview(cx: &CommandContext, options: &ListOptions) -> Result<Exit> {
    if options.remote {
        return Err(
            ExitError::usage("--remote needs a resource, e.g. `gled list jobs --remote`").into(),
        );
    }
    let mut t = Table::new("", &["resource", "rows", "about"]);
    for res in Resource::ALL {
        let (targets, _) = sources(cx, res)?;
        let mut n = 0usize;
        for (_, ws) in &targets {
            n += local_table(res, ws).map(|t| t.rows.len()).unwrap_or(0);
        }
        t.rows
            .push(vec![res.name().into(), n.into(), res.spec().about.into()]);
    }
    sql::print(cx, options.format, &[t])?;
    if !cx.out.json && options.format == Format::Table {
        eprintln!("\n`gled list RESOURCE --help` for filters; `gled ls` is short for `gled list`.");
    }
    Ok(Exit::Ok)
}

pub fn run_resource(cx: &CommandContext, resource: Resource, options: ListOptions) -> Result<Exit> {
    let q = options.query()?;
    let (targets, multi) = sources(cx, resource)?;
    let mut combined = if options.remote {
        remote_tables(cx, resource, &options, &q, &targets, multi)?
    } else {
        let mut combined = Table::default();
        for (label, ws) in &targets {
            let t = local_table(resource, ws).map_err(|e| anyhow::anyhow!("{label}: {e}"))?;
            let t = if multi {
                t.with_leading("project", label)
            } else {
                t
            };
            combined.extend(t);
        }
        combined
    };
    if resource == Resource::Mrs && !multi {
        add_local_column(&targets[0].1, &mut combined);
    }
    let matched = list::apply(resource, &mut combined, &q).map_err(ExitError::usage)?;
    let defaults = list::default_columns(resource, &combined);
    let format = if cx.out.json {
        Format::Json
    } else {
        options.format
    };
    let shown = match (&options.columns, format) {
        (Some(c), _) => list::select(&combined, c, &defaults).map_err(ExitError::usage)?,
        (None, Format::Table) => {
            list::select(&combined, &defaults.join(","), &defaults).map_err(ExitError::usage)?
        }
        (None, _) => combined,
    };
    if format == Format::Table {
        if shown.rows.is_empty() {
            cx.out.text(&format!("No {} match.", resource.name()))?;
        } else {
            sql::print(cx, format, &[list::format_table(resource, &shown)])?;
        }
        if matched > shown.rows.len() && !cx.global.quiet {
            eprintln!(
                "{} of {matched} shown (--limit N, --all for everything)",
                shown.rows.len()
            );
        }
    } else {
        sql::print(cx, format, &[shown])?;
    }
    Ok(Exit::Ok)
}

fn add_local_column(workspace: &Workspace, table: &mut Table) {
    let Ok(Some(chain)) = workspace::discover(&workspace.root) else {
        return;
    };
    let Ok(cfg) = Config::load(Some(&chain)) else {
        return;
    };
    let Some(repo) = cfg
        .path("repo.path")
        .and_then(|p| crate::git::Repo::open(&p).ok())
    else {
        return;
    };
    let Some(src) = table.columns.iter().position(|c| c == "source_branch") else {
        return;
    };
    let branches = repo.local_branches().unwrap_or_default();
    table.columns.push("local".into());
    for row in &mut table.rows {
        let b = row[src].as_str().unwrap_or_default();
        row.push(Value::from(if branches.iter().any(|x| x == b) {
            "yes"
        } else {
            ""
        }));
    }
}

fn remote_tables(
    cx: &CommandContext,
    resource: Resource,
    options: &ListOptions,
    query: &Query,
    targets: &[(String, Workspace)],
    multi: bool,
) -> Result<Table> {
    let chain = cx.require_chain()?;
    let cfg = Config::load(Some(&chain))?;
    let target = chain
        .iter()
        .find_map(|w| session::Target::from_workspace(w).ok().flatten())
        .ok_or_else(|| ExitError::usage("this workspace has no GitLab URL; re-run `gled init`"))?;
    let cred =
        auth::resolve(Some(&chain), &target.host, |k| std::env::var(k).ok())?.ok_or_else(|| {
            ExitError::new(
                Exit::Error,
                format!("no token for {}; run `gled auth login`", target.host),
            )
        })?;
    let client = session::client(&cfg, &target, cred.token)?;
    let ropts = remote::FetchOptions {
        max: options.remote_max.max(1),
        state: query.filters.effective_state(&resource.spec()),
        status: query.filters.status.clone(),
        git_ref: query.filters.git_ref.clone(),
    };
    let mut combined = Table::default();
    let mut truncated = Vec::new();
    for (label, ws) in targets {
        let store = ws.store()?;
        let (fetched, store) = if resource == Resource::Projects && ws.kind != Kind::Project {
            let gid = store.meta("group_id")?.and_then(|g| g.parse().ok());
            let f = cx
                .block_on(remote::fetch_projects(&client, gid, ropts.max))
                .map_err(anyhow::Error::msg)?;
            let s = remote::load(resource, &f.items)?;
            (f.truncated, s)
        } else {
            let pid: u64 = store
                .meta("project_id")?
                .and_then(|p| p.parse().ok())
                .ok_or_else(|| {
                    ExitError::usage(format!("{label}: no project id; re-run `gled init`"))
                })?;
            let f = cx
                .block_on(remote::fetch(&client, pid, resource, &ropts))
                .map_err(|e| {
                    anyhow::anyhow!(
                        "{}{e}",
                        if multi {
                            format!("{label}: ")
                        } else {
                            String::new()
                        }
                    )
                })?;
            let s = if resource == Resource::Projects {
                remote::load_self(&f.items[0])?
            } else {
                remote::load(resource, &f.items)?
            };
            (f.truncated, s)
        };
        if fetched {
            truncated.push(label.clone());
        }
        let sql = if resource == Resource::Projects && ws.kind == Kind::Project {
            list::PROJECT_SELF_SQL
        } else {
            resource.spec().sql
        };
        let t = crate::report::query(&store, "", sql, &[])?;
        combined.extend(if multi {
            t.with_leading("project", label)
        } else {
            t
        });
    }
    if !truncated.is_empty() && !cx.global.quiet {
        let which = if multi {
            format!(" ({})", truncated.join(", "))
        } else {
            String::new()
        };
        eprintln!(
            "warning: only the newest {} {} were fetched{which}; raise --remote-max for older ones",
            ropts.max,
            resource.name()
        );
    }
    Ok(combined)
}
