//! `gled list`: one listing engine for every mirrored resource (ADR-0017, plan 0016).
//!
//! A resource is a fixed SQL query; its rows are filtered, sorted and limited here, in Rust, so
//! local and `--remote` listings (an in-memory DB filled from the API) behave identically.

pub mod remote;

use std::cmp::Ordering;

use clap::ValueEnum;
use globset::{GlobBuilder, GlobMatcher};
use serde_json::Value;

use crate::report::Table;

/// Listable resources. The order is the order of `gled list` without arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ValueEnum)]
pub enum Res {
    #[value(alias = "mr", alias = "merge-requests")]
    Mrs,
    #[value(alias = "issue")]
    Issues,
    #[value(alias = "comment", alias = "notes")]
    Comments,
    #[value(alias = "pipeline", alias = "pl")]
    Pipelines,
    #[value(alias = "job")]
    Jobs,
    #[value(alias = "artifact")]
    Artifacts,
    #[value(alias = "package", alias = "pkg")]
    Packages,
    #[value(alias = "deployment", alias = "deploys")]
    Deployments,
    #[value(alias = "environment", alias = "envs", alias = "env")]
    Environments,
    #[value(alias = "schedule")]
    Schedules,
    #[value(alias = "variable", alias = "vars")]
    Variables,
    #[value(alias = "branch")]
    Branches,
    #[value(alias = "tag")]
    Tags,
    #[value(alias = "release")]
    Releases,
    #[value(alias = "label")]
    Labels,
    #[value(alias = "milestone")]
    Milestones,
    #[value(alias = "member")]
    Members,
    Wiki,
    #[value(alias = "project")]
    Projects,
}

/// How a resource is queried and which columns the named flags use.
#[derive(Debug, Clone, Copy)]
pub struct Spec {
    pub about: &'static str,
    pub sql: &'static str,
    /// Default text columns.
    pub columns: &'static [&'static str],
    pub sort: &'static str,
    pub time: Option<&'static str>,
    pub size: Option<&'static str>,
    pub name: Option<&'static str>,
    pub state: Option<&'static str>,
    pub default_state: Option<&'static str>,
    pub status: Option<&'static str>,
    pub author: Option<&'static str>,
    pub assignee: Option<&'static str>,
    pub reviewer: Option<&'static str>,
    pub label: Option<&'static str>,
    pub git_ref: Option<&'static str>,
}

const BASE: Spec = Spec {
    about: "",
    sql: "",
    columns: &[],
    sort: "",
    time: None,
    size: None,
    name: None,
    state: None,
    default_state: None,
    status: None,
    author: None,
    assignee: None,
    reviewer: None,
    label: None,
    git_ref: None,
};

/// `projects` in a project workspace (the root variant is in the spec).
pub const PROJECT_SELF_SQL: &str =
    "SELECT path_with_namespace AS path, '.' AS local_dir, archived, visibility,
        default_branch, json_extract(raw, '$.last_activity_at') AS last_activity_at, web_url
     FROM project";

impl Res {
    pub const ALL: [Res; 19] = [
        Res::Mrs,
        Res::Issues,
        Res::Comments,
        Res::Pipelines,
        Res::Jobs,
        Res::Artifacts,
        Res::Packages,
        Res::Deployments,
        Res::Environments,
        Res::Schedules,
        Res::Variables,
        Res::Branches,
        Res::Tags,
        Res::Releases,
        Res::Labels,
        Res::Milestones,
        Res::Members,
        Res::Wiki,
        Res::Projects,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Res::Mrs => "mrs",
            Res::Issues => "issues",
            Res::Comments => "comments",
            Res::Pipelines => "pipelines",
            Res::Jobs => "jobs",
            Res::Artifacts => "artifacts",
            Res::Packages => "packages",
            Res::Deployments => "deployments",
            Res::Environments => "environments",
            Res::Schedules => "schedules",
            Res::Variables => "variables",
            Res::Branches => "branches",
            Res::Tags => "tags",
            Res::Releases => "releases",
            Res::Labels => "labels",
            Res::Milestones => "milestones",
            Res::Members => "members",
            Res::Wiki => "wiki",
            Res::Projects => "projects",
        }
    }

    pub fn spec(self) -> Spec {
        match self {
            Res::Mrs => Spec {
                about: "merge requests",
                sql: "SELECT *, source_branch || ' → ' || target_branch AS branch FROM v_merge_requests",
                columns: &["iid", "state", "title", "author", "branch", "updated_at"],
                sort: "updated_at:desc",
                time: Some("updated_at"),
                name: Some("title"),
                state: Some("state"),
                default_state: Some("opened"),
                author: Some("author"),
                assignee: Some("assignees"),
                reviewer: Some("reviewers"),
                label: Some("labels"),
                ..BASE
            },
            Res::Issues => Spec {
                about: "issues",
                sql: "SELECT * FROM v_issues",
                columns: &["iid", "state", "title", "author", "labels", "updated_at"],
                sort: "updated_at:desc",
                time: Some("updated_at"),
                name: Some("title"),
                state: Some("state"),
                default_state: Some("opened"),
                author: Some("author"),
                assignee: Some("assignees"),
                label: Some("labels"),
                ..BASE
            },
            Res::Comments => Spec {
                about: "comments on MRs and issues (no system notes)",
                sql: "SELECT id, CASE noteable_type WHEN 'MergeRequest' THEN '!' ELSE '#' END || noteable_iid AS item,
                        noteable_type, noteable_iid, author, internal, resolvable, resolved, created_at, updated_at, body
                      FROM v_notes WHERE system = 0",
                columns: &["item", "author", "resolved", "created_at", "body"],
                sort: "created_at:desc",
                time: Some("created_at"),
                name: Some("body"),
                author: Some("author"),
                ..BASE
            },
            Res::Pipelines => Spec {
                about: "CI/CD pipelines",
                sql: "SELECT * FROM v_pipelines",
                columns: &["id", "status", "ref", "sha", "user", "created_at", "duration", "jobs", "failed_jobs"],
                sort: "id:desc",
                time: Some("created_at"),
                name: Some("ref"),
                status: Some("status"),
                author: Some("user"),
                git_ref: Some("ref"),
                ..BASE
            },
            Res::Jobs => Spec {
                about: "CI/CD jobs",
                sql: "SELECT * FROM v_jobs",
                columns: &["id", "pipeline_id", "name", "stage", "status", "ref", "duration", "finished_at", "artifacts_size"],
                sort: "id:desc",
                time: Some("created_at"),
                size: Some("artifacts_size"),
                name: Some("name"),
                status: Some("status"),
                author: Some("user"),
                git_ref: Some("ref"),
                ..BASE
            },
            Res::Artifacts => Spec {
                about: "job artifacts (logs excluded)",
                sql: "SELECT * FROM v_artifacts",
                columns: &["job_id", "job", "ref", "file_type", "filename", "size", "created_at", "expire_at"],
                sort: "created_at:desc",
                time: Some("created_at"),
                size: Some("size"),
                name: Some("job"),
                git_ref: Some("ref"),
                ..BASE
            },
            Res::Packages => Spec {
                about: "packages in the package registry",
                sql: "SELECT * FROM v_packages",
                columns: &["id", "name", "version", "package_type", "status", "size", "files", "created_at"],
                sort: "created_at:desc",
                time: Some("created_at"),
                size: Some("size"),
                name: Some("name"),
                status: Some("status"),
                ..BASE
            },
            Res::Deployments => Spec {
                about: "deployments",
                sql: "SELECT d.id, d.iid, d.environment_name AS environment, d.ref, d.sha, d.status, u.username AS user,
                        d.created_at, d.updated_at, d.finished_at
                      FROM deployments d LEFT JOIN users u ON u.id = d.user_id",
                columns: &["id", "environment", "ref", "sha", "status", "user", "created_at"],
                sort: "id:desc",
                time: Some("created_at"),
                name: Some("environment"),
                status: Some("status"),
                author: Some("user"),
                git_ref: Some("ref"),
                ..BASE
            },
            Res::Environments => Spec {
                about: "environments",
                sql: "SELECT id, name, state, tier, external_url, created_at, updated_at FROM environments",
                columns: &["name", "state", "tier", "external_url", "updated_at"],
                sort: "name",
                time: Some("updated_at"),
                name: Some("name"),
                state: Some("state"),
                ..BASE
            },
            Res::Schedules => Spec {
                about: "pipeline schedules",
                sql: "SELECT s.id, s.description, s.ref, s.cron, s.cron_timezone, s.active, s.next_run_at,
                        u.username AS owner
                      FROM pipeline_schedules s LEFT JOIN users u ON u.id = s.owner_id",
                columns: &["id", "description", "ref", "cron", "active", "next_run_at", "owner"],
                sort: "id",
                name: Some("description"),
                git_ref: Some("ref"),
                ..BASE
            },
            Res::Variables => Spec {
                about: "CI/CD variables (names only, never values)",
                sql: "SELECT key, environment_scope, variable_type, protected, masked, hidden, description
                      FROM ci_variables",
                columns: &["key", "environment_scope", "variable_type", "protected", "masked"],
                sort: "key",
                name: Some("key"),
                ..BASE
            },
            Res::Branches => Spec {
                about: "repository branches",
                sql: "SELECT name, commit_sha, commit_date, merged, protected, is_default,
                        json_extract(raw, '$.commit.author_name') AS author, json_extract(raw, '$.web_url') AS web_url
                      FROM branches",
                columns: &["name", "commit_sha", "author", "commit_date", "merged", "protected", "is_default"],
                sort: "commit_date:desc",
                time: Some("commit_date"),
                name: Some("name"),
                author: Some("author"),
                ..BASE
            },
            Res::Tags => Spec {
                about: "repository tags",
                sql: "SELECT name, commit_sha, message, protected,
                        COALESCE(created_at, json_extract(raw, '$.commit.created_at')) AS created_at
                      FROM tags",
                columns: &["name", "commit_sha", "protected", "created_at", "message"],
                sort: "created_at:desc",
                time: Some("created_at"),
                name: Some("name"),
                ..BASE
            },
            Res::Releases => Spec {
                about: "releases",
                sql: "SELECT r.tag_name, r.name, u.username AS author, r.created_at, r.released_at
                      FROM releases r LEFT JOIN users u ON u.id = r.author_id",
                columns: &["tag_name", "name", "author", "released_at"],
                sort: "released_at:desc",
                time: Some("released_at"),
                name: Some("tag_name"),
                author: Some("author"),
                ..BASE
            },
            Res::Labels => Spec {
                about: "labels",
                sql: "SELECT name, color, priority, is_project_label, description FROM labels",
                columns: &["name", "color", "priority", "is_project_label", "description"],
                sort: "name",
                name: Some("name"),
                ..BASE
            },
            Res::Milestones => Spec {
                about: "milestones",
                sql: "SELECT iid, title, state, start_date, due_date, created_at, updated_at,
                        json_extract(raw, '$.web_url') AS web_url
                      FROM milestones",
                columns: &["iid", "title", "state", "start_date", "due_date"],
                sort: "due_date:desc",
                time: Some("updated_at"),
                name: Some("title"),
                state: Some("state"),
                ..BASE
            },
            Res::Members => Spec {
                about: "project members (including inherited)",
                sql: "SELECT u.username, u.name, m.access_level,
                        CASE m.access_level WHEN 5 THEN 'minimal' WHEN 10 THEN 'guest' WHEN 15 THEN 'planner'
                          WHEN 20 THEN 'reporter' WHEN 30 THEN 'developer' WHEN 40 THEN 'maintainer'
                          WHEN 50 THEN 'owner' ELSE '' END AS role,
                        m.expires_at, u.state
                      FROM members m LEFT JOIN users u ON u.id = m.user_id",
                columns: &["username", "name", "role", "expires_at"],
                sort: "access_level:desc,username",
                name: Some("username"),
                ..BASE
            },
            Res::Wiki => Spec {
                about: "wiki pages",
                sql: "SELECT slug, title, format, length(content) AS size FROM wiki_pages",
                columns: &["slug", "title", "format", "size"],
                sort: "slug",
                size: Some("size"),
                name: Some("title"),
                ..BASE
            },
            Res::Projects => Spec {
                about: "projects of this group/instance root (or this project)",
                sql: "SELECT path_with_namespace AS path, local_dir, archived,
                        json_extract(raw, '$.visibility') AS visibility,
                        json_extract(raw, '$.default_branch') AS default_branch,
                        json_extract(raw, '$.last_activity_at') AS last_activity_at,
                        json_extract(raw, '$.web_url') AS web_url
                      FROM projects_index",
                columns: &["path", "visibility", "default_branch", "archived", "last_activity_at"],
                sort: "path",
                time: Some("last_activity_at"),
                name: Some("path"),
                ..BASE
            },
        }
    }

    /// Whether the rows live in each project's DB (`false`: the root's own DB).
    pub fn per_project(self) -> bool {
        self != Res::Projects
    }
}

/// Named filters (each maps to one column of the resource) plus `--where` expressions.
#[derive(Debug, Clone, Default)]
pub struct Filters {
    /// `None`: the resource default; `all`: no state filter.
    pub state: Option<String>,
    pub status: Vec<String>,
    pub author: Option<String>,
    pub assignee: Option<String>,
    pub reviewer: Option<String>,
    pub labels: Vec<String>,
    pub git_ref: Option<String>,
    pub name: Option<String>,
    pub since: Option<jiff::Timestamp>,
    pub older_than: Option<jiff::Timestamp>,
    pub larger_than: Option<u64>,
    pub smaller_than: Option<u64>,
    pub wheres: Vec<String>,
}

impl Filters {
    /// The effective `--state` (the resource default unless given; `all` lifts it).
    pub fn effective_state(&self, spec: &Spec) -> Option<String> {
        match self.state.as_deref() {
            Some("all") => None,
            Some(s) => Some(s.to_string()),
            None => spec.default_state.map(str::to_string),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Glob,
    NotGlob,
}

/// A parsed `--where` expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Where {
    pub column: String,
    pub op: Op,
    pub value: String,
}

/// Parse `COLUMN OP VALUE` (operators `= != > >= < <= ~ !~`).
pub fn parse_where(s: &str) -> Result<Where, String> {
    // Two-character operators first.
    const OPS: [(&str, Op); 8] = [
        ("!=", Op::Ne),
        (">=", Op::Ge),
        ("<=", Op::Le),
        ("!~", Op::NotGlob),
        ("=", Op::Eq),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("~", Op::Glob),
    ];
    let pos = s
        .char_indices()
        .find(|(_, c)| matches!(c, '=' | '!' | '<' | '>' | '~'))
        .map(|(i, _)| i)
        .ok_or_else(|| {
            format!("--where {s:?}: expected COLUMN OP VALUE with one of = != > >= < <= ~ !~")
        })?;
    let (col, rest) = s.split_at(pos);
    let (sym, op) = OPS
        .iter()
        .find(|(sym, _)| rest.starts_with(sym))
        .ok_or_else(|| format!("--where {s:?}: unknown operator"))?;
    let column = col.trim().to_string();
    if column.is_empty() {
        return Err(format!("--where {s:?}: missing column"));
    }
    Ok(Where {
        column,
        op: *op,
        value: rest[sym.len()..].trim().to_string(),
    })
}

/// One sort key: column index, descending.
pub type SortKey = (usize, bool);

/// Resolve a column name: exact, or with `_at` appended (`updated` → `updated_at`).
pub fn column_index(columns: &[String], name: &str) -> Option<usize> {
    let name = name.trim().to_lowercase();
    columns
        .iter()
        .position(|c| *c == name)
        .or_else(|| columns.iter().position(|c| *c == format!("{name}_at")))
}

fn unknown_column(name: &str, columns: &[String]) -> String {
    format!("unknown column {name:?}; columns: {}", columns.join(", "))
}

/// Parse `KEY[:asc|desc],…`.
pub fn parse_sort(spec: &str, columns: &[String]) -> Result<Vec<SortKey>, String> {
    let mut keys = Vec::new();
    for part in spec.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, dir) = part.split_once(':').unwrap_or((part, "asc"));
        let desc = match dir.trim().to_lowercase().as_str() {
            "asc" => false,
            "desc" => true,
            other => {
                return Err(format!(
                    "--sort {part:?}: direction {other:?} is not asc or desc"
                ));
            }
        };
        let i = column_index(columns, name)
            .ok_or_else(|| format!("--sort: {}", unknown_column(name, columns)))?;
        keys.push((i, desc));
    }
    Ok(keys)
}

fn is_time_column(name: &str) -> bool {
    name.ends_with("_at") || name.ends_with("_date")
}

fn is_size_column(name: &str) -> bool {
    name == "size" || name.ends_with("_size")
}

fn is_duration_column(name: &str) -> bool {
    name.ends_with("duration")
}

/// Parse a time bound: an RFC 3339 time, a date, or a duration ago (`7d`).
fn parse_time(s: &str) -> Result<jiff::Timestamp, String> {
    if let Some(t) = parse_row_time(s) {
        return Ok(t);
    }
    let d = crate::config::registry::parse_duration(s)?;
    let d = jiff::SignedDuration::try_from(d).map_err(|e| e.to_string())?;
    jiff::Timestamp::now()
        .checked_sub(d)
        .map_err(|e| e.to_string())
}

/// A row's time value: RFC 3339 or a plain date (midnight UTC).
fn parse_row_time(s: &str) -> Option<jiff::Timestamp> {
    if let Ok(t) = s.parse::<jiff::Timestamp>() {
        return Some(t);
    }
    let date: jiff::civil::Date = s.get(..10)?.parse().ok()?;
    date.to_zoned(jiff::tz::TimeZone::UTC)
        .ok()
        .map(|z| z.timestamp())
}

fn glob(pattern: &str) -> Result<GlobMatcher, String> {
    GlobBuilder::new(pattern)
        .case_insensitive(true)
        .literal_separator(false)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|e| format!("bad pattern {pattern:?}: {e}"))
}

/// A compiled row test.
enum Test {
    /// Case-insensitive equality with one of the values (`""` also matches null).
    In(Vec<String>),
    /// A comma-joined list column contains the value.
    ListHas(String),
    Glob(GlobMatcher, bool),
    Num(Op, f64),
    Time(Op, jiff::Timestamp),
    Text(Op, String),
}

struct Pred {
    col: usize,
    test: Test,
}

fn text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::Bool(b) => Some(f64::from(u8::from(*b))),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn cmp_ok(op: Op, o: Ordering) -> bool {
    match op {
        Op::Eq => o == Ordering::Equal,
        Op::Ne => o != Ordering::Equal,
        Op::Gt => o == Ordering::Greater,
        Op::Ge => o != Ordering::Less,
        Op::Lt => o == Ordering::Less,
        Op::Le => o != Ordering::Greater,
        Op::Glob | Op::NotGlob => false,
    }
}

impl Pred {
    fn matches(&self, row: &[Value]) -> bool {
        let v = &row[self.col];
        match &self.test {
            Test::In(values) => {
                let s = text(v).unwrap_or_default().to_lowercase();
                values.contains(&s)
            }
            Test::ListHas(x) => text(v)
                .unwrap_or_default()
                .split(',')
                .any(|p| p.trim().eq_ignore_ascii_case(x)),
            Test::Glob(g, negate) => text(v).is_some_and(|s| g.is_match(&s)) != *negate,
            Test::Num(op, x) => match num(v) {
                Some(n) => cmp_ok(*op, n.partial_cmp(x).unwrap_or(Ordering::Equal)),
                None => *op == Op::Ne,
            },
            Test::Time(op, t) => match text(v).as_deref().and_then(parse_row_time) {
                Some(rt) => cmp_ok(*op, rt.cmp(t)),
                None => *op == Op::Ne,
            },
            Test::Text(op, x) => match text(v) {
                Some(s) => cmp_ok(*op, s.to_lowercase().cmp(x)),
                None => *op == Op::Ne || (*op == Op::Eq && x.is_empty()),
            },
        }
    }
}

/// The flag → column table for "does not apply" errors.
fn flag_column(spec: &Spec, flag: &str) -> Option<&'static str> {
    match flag {
        "--state" => spec.state,
        "--status" => spec.status,
        "--author" => spec.author,
        "--assignee" => spec.assignee,
        "--reviewer" => spec.reviewer,
        "--label" => spec.label,
        "--ref" => spec.git_ref,
        "--name" => spec.name,
        "--since" | "--older-than" => spec.time,
        "--larger-than" | "--smaller-than" => spec.size,
        _ => None,
    }
}

fn not_applicable(res: Res, flag: &str) -> String {
    let ok: Vec<&str> = Res::ALL
        .iter()
        .filter(|r| flag_column(&r.spec(), flag).is_some())
        .map(|r| r.name())
        .collect();
    format!(
        "{flag} does not apply to {}; it works with: {}",
        res.name(),
        ok.join(", ")
    )
}

/// The `--where` value for a column, typed by the column name and its data.
fn typed(w: &Where, col: usize, name: &str, rows: &[Vec<Value>]) -> Result<Test, String> {
    if matches!(w.op, Op::Glob | Op::NotGlob) {
        return Ok(Test::Glob(glob(&w.value)?, w.op == Op::NotGlob));
    }
    let numeric = rows
        .iter()
        .map(|r| &r[col])
        .find(|v| !v.is_null())
        .is_some_and(|v| v.is_number() || v.is_boolean());
    if is_time_column(name) {
        return Ok(Test::Time(
            w.op,
            parse_time(&w.value).map_err(|e| format!("--where {name}: {e}"))?,
        ));
    }
    if numeric || is_size_column(name) || is_duration_column(name) {
        let v = w.value.to_lowercase();
        let n = match v.as_str() {
            "true" | "yes" => Some(1.0),
            "false" | "no" => Some(0.0),
            _ => v.parse::<f64>().ok(),
        };
        let n = match n {
            Some(n) => n,
            None if is_size_column(name) => crate::config::registry::parse_size(&w.value)
                .map_err(|e| format!("--where {name}: {e}"))?
                as f64,
            None if is_duration_column(name) => crate::config::registry::parse_duration(&w.value)
                .map_err(|e| format!("--where {name}: {e}"))?
                .as_secs_f64(),
            None if numeric => {
                return Err(format!("--where {name}: {:?} is not a number", w.value));
            }
            None => return Ok(Test::Text(w.op, v)),
        };
        return Ok(Test::Num(w.op, n));
    }
    Ok(Test::Text(w.op, w.value.to_lowercase()))
}

/// A complete listing request.
#[derive(Debug, Clone, Default)]
pub struct Query {
    pub filters: Filters,
    /// `None`: the resource default.
    pub sort: Option<String>,
    pub reverse: bool,
    /// `None`: everything.
    pub limit: Option<usize>,
}

fn compile(res: Res, table: &Table, f: &Filters) -> Result<Vec<Pred>, String> {
    let spec = res.spec();
    let col = |flag: &str| -> Result<usize, String> {
        let name = flag_column(&spec, flag).ok_or_else(|| not_applicable(res, flag))?;
        column_index(&table.columns, name).ok_or_else(|| unknown_column(name, &table.columns))
    };
    let lower = |s: &str| s.to_lowercase();
    let mut preds = Vec::new();
    if let Some(s) = f.effective_state(&spec) {
        if spec.state.is_none() {
            return Err(not_applicable(res, "--state"));
        }
        preds.push(Pred {
            col: col("--state")?,
            test: Test::In(s.split(',').map(lower).collect()),
        });
    }
    if !f.status.is_empty() {
        preds.push(Pred {
            col: col("--status")?,
            test: Test::In(f.status.iter().map(|s| lower(s)).collect()),
        });
    }
    for (flag, v) in [
        ("--author", &f.author),
        ("--assignee", &f.assignee),
        ("--reviewer", &f.reviewer),
    ] {
        if let Some(v) = v {
            let test = if flag == "--author" {
                Test::In(vec![lower(v)])
            } else {
                Test::ListHas(v.clone())
            };
            preds.push(Pred {
                col: col(flag)?,
                test,
            });
        }
    }
    for l in &f.labels {
        preds.push(Pred {
            col: col("--label")?,
            test: Test::ListHas(l.clone()),
        });
    }
    if let Some(r) = &f.git_ref {
        preds.push(Pred {
            col: col("--ref")?,
            test: Test::Glob(glob(r)?, false),
        });
    }
    if let Some(n) = &f.name {
        // A plain word matches anywhere; a pattern with wildcards matches as a glob.
        let pattern = if n.contains(['*', '?', '[']) {
            n.clone()
        } else {
            format!("*{n}*")
        };
        preds.push(Pred {
            col: col("--name")?,
            test: Test::Glob(glob(&pattern)?, false),
        });
    }
    if let Some(t) = f.since {
        preds.push(Pred {
            col: col("--since")?,
            test: Test::Time(Op::Ge, t),
        });
    }
    if let Some(t) = f.older_than {
        preds.push(Pred {
            col: col("--older-than")?,
            test: Test::Time(Op::Lt, t),
        });
    }
    if let Some(n) = f.larger_than {
        preds.push(Pred {
            col: col("--larger-than")?,
            test: Test::Num(Op::Gt, n as f64),
        });
    }
    if let Some(n) = f.smaller_than {
        preds.push(Pred {
            col: col("--smaller-than")?,
            test: Test::Num(Op::Lt, n as f64),
        });
    }
    for w in &f.wheres {
        let w = parse_where(w)?;
        let i = column_index(&table.columns, &w.column)
            .ok_or_else(|| format!("--where: {}", unknown_column(&w.column, &table.columns)))?;
        let test = typed(&w, i, &table.columns[i], &table.rows)?;
        preds.push(Pred { col: i, test });
    }
    Ok(preds)
}

/// Compare cells: numbers numerically, text case-insensitively; nulls are handled by the caller.
fn cmp_values(a: &Value, b: &Value) -> Ordering {
    match (
        num(a).filter(|_| !a.is_string()),
        num(b).filter(|_| !b.is_string()),
    ) {
        (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        _ => {
            let (x, y) = (text(a).unwrap_or_default(), text(b).unwrap_or_default());
            x.to_lowercase()
                .cmp(&y.to_lowercase())
                .then_with(|| x.cmp(&y))
        }
    }
}

pub fn sort_rows(rows: &mut [Vec<Value>], keys: &[SortKey]) {
    rows.sort_by(|a, b| {
        for &(i, desc) in keys {
            let o = match (a[i].is_null(), b[i].is_null()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater, // nulls last either way
                (false, true) => Ordering::Less,
                (false, false) => {
                    let o = cmp_values(&a[i], &b[i]);
                    if desc { o.reverse() } else { o }
                }
            };
            if o != Ordering::Equal {
                return o;
            }
        }
        Ordering::Equal
    });
}

/// Filter, sort and limit `table` in place; returns the number of rows that matched.
pub fn apply(res: Res, table: &mut Table, q: &Query) -> Result<usize, String> {
    let preds = compile(res, table, &q.filters)?;
    table.rows.retain(|r| preds.iter().all(|p| p.matches(r)));
    let spec = q.sort.as_deref().unwrap_or(res.spec().sort);
    let mut keys = parse_sort(spec, &table.columns)?;
    if q.sort.is_none() && table.columns.first().is_some_and(|c| c == "project") {
        keys.push((0, false));
    }
    sort_rows(&mut table.rows, &keys);
    if q.reverse {
        table.rows.reverse();
    }
    let matched = table.rows.len();
    if let Some(n) = q.limit {
        table.rows.truncate(n);
    }
    Ok(matched)
}

/// Keep only `columns` (in that order). `+a,+b` adds to `defaults` instead.
pub fn select(table: &Table, spec: &str, defaults: &[String]) -> Result<Table, String> {
    let parts: Vec<&str> = spec
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let names: Vec<String> = if !parts.is_empty() && parts.iter().all(|p| p.starts_with('+')) {
        defaults
            .iter()
            .cloned()
            .chain(parts.iter().map(|p| p[1..].to_string()))
            .collect()
    } else {
        parts.iter().map(|p| p.to_string()).collect()
    };
    let idx = names
        .iter()
        .map(|n| {
            column_index(&table.columns, n)
                .ok_or_else(|| format!("--columns: {}", unknown_column(n, &table.columns)))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Table {
        name: table.name.clone(),
        columns: idx.iter().map(|&i| table.columns[i].clone()).collect(),
        rows: table
            .rows
            .iter()
            .map(|r| idx.iter().map(|&i| r[i].clone()).collect())
            .collect(),
    })
}

/// The default text columns, with `project` first in group roots.
pub fn default_columns(res: Res, table: &Table) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if table.columns.first().is_some_and(|c| c == "project") {
        out.push("project".into());
    }
    out.extend(
        res.spec()
            .columns
            .iter()
            .filter(|c| table.columns.iter().any(|t| t == *c))
            .map(|c| c.to_string()),
    );
    if let Some(l) = table.columns.iter().find(|c| *c == "local") {
        out.push(l.clone());
    }
    out
}

const BOOL_COLUMNS: &[&str] = &[
    "draft",
    "confidential",
    "merged",
    "protected",
    "is_default",
    "allow_failure",
    "retried",
    "archived",
    "active",
    "masked",
    "hidden",
    "resolved",
    "resolvable",
    "internal",
    "is_child",
    "is_project_label",
];

fn shorten(s: &str, n: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= n {
        return one_line;
    }
    let mut out: String = one_line.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// One cell for text output.
pub fn format_cell(
    res: Res,
    column: &str,
    v: &Value,
    row: &dyn Fn(&str) -> Option<Value>,
) -> String {
    if v.is_null() {
        return String::new();
    }
    if BOOL_COLUMNS.contains(&column) {
        return if num(v).is_some_and(|n| n != 0.0) {
            "yes".into()
        } else {
            String::new()
        };
    }
    match (res, column) {
        (Res::Mrs, "iid") => return format!("!{v}"),
        (Res::Issues, "iid") | (Res::Milestones, "iid") => return format!("#{v}"),
        (Res::Pipelines, "id")
        | (Res::Jobs, "id")
        | (Res::Jobs, "pipeline_id")
        | (Res::Artifacts, "pipeline_id") => {
            return format!("#{v}");
        }
        (Res::Mrs, "title") => {
            let t = text(v).unwrap_or_default();
            let draft = row("draft").and_then(|d| num(&d)).is_some_and(|d| d != 0.0);
            let t = if draft {
                format!("Draft: {}", crate::doc::strip_draft_prefix(&t))
            } else {
                t
            };
            return shorten(&t, 60);
        }
        _ => {}
    }
    match column {
        c if is_size_column(c) => {
            num(v).map_or_else(String::new, |n| crate::output::human_size(n as u64))
        }
        c if is_duration_column(c) => num(v).map_or_else(String::new, crate::follow::duration),
        c if is_time_column(c) => crate::doc::build::short_time(&text(v).unwrap_or_default()),
        "sha" | "commit_sha" => text(v).unwrap_or_default().chars().take(8).collect(),
        "title" | "body" | "description" | "message" | "name" if res != Res::Jobs => {
            shorten(&text(v).unwrap_or_default(), 60)
        }
        _ => crate::report::cell(v),
    }
}

/// A text table with formatted cells and upper-case headers.
pub fn format_table(res: Res, t: &Table) -> Table {
    let mut out = Table {
        name: t.name.clone(),
        columns: t.columns.iter().map(|c| c.to_uppercase()).collect(),
        rows: Vec::with_capacity(t.rows.len()),
    };
    for r in &t.rows {
        let lookup = |name: &str| {
            t.columns
                .iter()
                .position(|c| c == name)
                .map(|i| r[i].clone())
        };
        out.rows.push(
            t.columns
                .iter()
                .zip(r)
                .map(|(c, v)| Value::String(format_cell(res, c, v, &lookup)))
                .collect(),
        );
    }
    out
}

#[cfg(test)]
mod tests;
