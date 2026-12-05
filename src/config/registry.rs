//! The registry of known config keys: type, default, scope and documentation.
//!
//! Every key gled reads must be registered here and documented in `docs/config.md` (generated
//! from [`markdown`]; a test keeps them in sync).

use std::path::Path;
use std::time::Duration;

/// Where a key may be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Any workspace, or the global config file.
    Any,
    /// Only a project workspace (never global or in a group/instance root).
    Project,
}

/// Value type of a key; determines validation and canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Bool,
    Int {
        min: i64,
        max: i64,
    },
    /// A duration such as `30s`, `90d`, `7d8h`.
    Duration,
    /// A duration, or the word `all`.
    DurationOrAll,
    /// A byte size such as `100MiB`.
    Size,
    Enum(&'static [&'static str]),
    Path,
}

impl Type {
    fn describe(self) -> String {
        match self {
            Type::Bool => "bool".into(),
            Type::Int { min, max } => format!("integer {min}..={max}"),
            Type::Duration => "duration".into(),
            Type::DurationOrAll => "duration or `all`".into(),
            Type::Size => "size".into(),
            Type::Enum(values) => values
                .iter()
                .map(|v| format!("`{v}`"))
                .collect::<Vec<_>>()
                .join(" \\| "),
            Type::Path => "path".into(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct KeyDef {
    pub name: &'static str,
    pub ty: Type,
    /// Canonical default value; `None` means unset by default.
    pub default: Option<&'static str>,
    pub scope: Scope,
    pub doc: &'static str,
}

impl KeyDef {
    /// The `GLED_*` environment variable that overrides this key.
    pub fn env_var(&self) -> String {
        format!("GLED_{}", self.name.replace(['.', '-'], "_").to_uppercase())
    }
}

/// All known keys, sorted by name.
pub const KEYS: &[KeyDef] = &[
    KeyDef {
        name: "api.concurrency",
        ty: Type::Int { min: 1, max: 64 },
        default: Some("8"),
        scope: Scope::Any,
        doc: "Maximum GitLab API requests in flight per host.",
    },
    KeyDef {
        name: "api.timeout",
        ty: Type::Duration,
        default: Some("30s"),
        scope: Scope::Any,
        doc: "Timeout for a single API request (`gled follow` uses at most 15s).",
    },
    KeyDef {
        name: "fetch.approvals",
        ty: Type::Bool,
        default: Some("true"),
        scope: Scope::Any,
        doc: "Fetch MR approvals (one request per changed MR).",
    },
    KeyDef {
        name: "fetch.artifacts",
        ty: Type::Bool,
        default: Some("false"),
        scope: Scope::Any,
        doc: "Download CI job artifact archives into `.gled/blobs/`. Artifact metadata is always synced.",
    },
    KeyDef {
        name: "fetch.ci_variable_values",
        ty: Type::Bool,
        default: Some("false"),
        scope: Scope::Any,
        doc: "Also store CI/CD variable values (secrets!) in the database. By default only keys and flags are stored.",
    },
    KeyDef {
        name: "fetch.max_blob_size",
        ty: Type::Size,
        default: Some("100MiB"),
        scope: Scope::Any,
        doc: "Skip downloading artifacts or package files larger than this.",
    },
    KeyDef {
        name: "fetch.packages",
        ty: Type::Bool,
        default: Some("false"),
        scope: Scope::Any,
        doc: "Download package files into `.gled/blobs/`. Package metadata is always synced.",
    },
    KeyDef {
        name: "fetch.pipelines.since",
        ty: Type::DurationOrAll,
        default: Some("90d"),
        scope: Scope::Any,
        doc: "How far back to fetch pipelines and jobs (`all` for the full history).",
    },
    KeyDef {
        name: "fetch.resource_events",
        ty: Type::Bool,
        default: Some("false"),
        scope: Scope::Any,
        doc: "Fetch label/state/milestone events of MRs and issues (richer flow reports, more requests).",
    },
    KeyDef {
        name: "fetch.users",
        ty: Type::Enum(&["members", "all"]),
        default: Some("members"),
        scope: Scope::Any,
        doc: "`members`: project members plus users referenced by fetched data. `all`: every user (admin token, instance workspace).",
    },
    KeyDef {
        name: "pull.jobs",
        ty: Type::Int { min: 1, max: 32 },
        default: Some("4"),
        scope: Scope::Any,
        doc: "Projects pulled in parallel in a group or instance workspace.",
    },
    KeyDef {
        name: "push.quick_actions",
        ty: Type::Enum(&["warn", "block", "allow"]),
        default: Some("warn"),
        scope: Scope::Any,
        doc: "What to do when pushed text contains `/quick-action` lines, which GitLab executes.",
    },
    KeyDef {
        name: "render.system_notes",
        ty: Type::Bool,
        default: Some("false"),
        scope: Scope::Any,
        doc: "Render system notes (\"added label X\") in MR/issue files. They are always in the database.",
    },
    KeyDef {
        name: "repo.path",
        ty: Type::Path,
        default: None,
        scope: Scope::Project,
        doc: "Path to a local git checkout of the project's source code (git integration).",
    },
    KeyDef {
        name: "sync.reconcile_every",
        ty: Type::Duration,
        default: Some("7d"),
        scope: Scope::Any,
        doc: "How often `pull` lists all ids to detect items deleted on the server.",
    },
    KeyDef {
        name: "tls.ca_file",
        ty: Type::Path,
        default: None,
        scope: Scope::Any,
        doc: "PEM file with extra CA certificates, added to the system trust store.",
    },
    KeyDef {
        name: "tls.insecure",
        ty: Type::Bool,
        default: Some("false"),
        scope: Scope::Any,
        doc: "Disable TLS certificate verification. Dangerous; gled warns on every run.",
    },
];

/// Look up a key definition.
pub fn get(name: &str) -> Option<&'static KeyDef> {
    KEYS.iter().find(|k| k.name == name)
}

/// The known key closest to `name`, if it is plausibly a typo.
pub fn suggest(name: &str) -> Option<&'static str> {
    KEYS.iter()
        .map(|k| (edit_distance(name, k.name), k.name))
        .filter(|&(d, _)| d <= 3)
        .min_by_key(|&(d, _)| d)
        .map(|(_, n)| n)
}

/// Validate `raw` for `def` and return its canonical text form. `cwd` resolves relative paths.
pub fn validate(def: &KeyDef, raw: &str, cwd: &Path) -> Result<String, String> {
    let s = raw.trim();
    match def.ty {
        Type::Bool => parse_bool(s)
            .map(|b| b.to_string())
            .ok_or_else(|| format!("expected true or false, got {raw:?}")),
        Type::Int { min, max } => match s.parse::<i64>() {
            Ok(n) if (min..=max).contains(&n) => Ok(n.to_string()),
            Ok(_) => Err(format!("must be between {min} and {max}")),
            Err(_) => Err(format!("expected an integer, got {raw:?}")),
        },
        Type::Duration => parse_duration(s).map(|_| s.to_lowercase()),
        Type::DurationOrAll => {
            if s.eq_ignore_ascii_case("all") {
                Ok("all".into())
            } else {
                parse_duration(s).map(|_| s.to_lowercase())
            }
        }
        Type::Size => parse_size(s).map(format_size),
        Type::Enum(values) => {
            let lower = s.to_lowercase();
            if values.contains(&lower.as_str()) {
                Ok(lower)
            } else {
                Err(format!("expected one of {}", values.join(", ")))
            }
        }
        Type::Path => {
            if s.is_empty() {
                return Err("expected a path".into());
            }
            let p = Path::new(s);
            let abs = if p.is_absolute() {
                p.to_path_buf()
            } else {
                cwd.join(p)
            };
            Ok(normalize_path(&abs).display().to_string())
        }
    }
}

pub fn parse_bool(s: &str) -> Option<bool> {
    match s.to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// Parse a positive duration such as `30s`, `90d`, `7d8h`, `2w`.
pub fn parse_duration(s: &str) -> Result<Duration, String> {
    let d = humantime::parse_duration(s)
        .map_err(|e| format!("invalid duration {s:?} ({e}); examples: 30s, 90d, 7d8h"))?;
    if d.is_zero() {
        return Err("duration must be greater than zero".into());
    }
    Ok(d)
}

/// Parse a byte size: a number with an optional unit (B, KB/MB/GB = powers of 1000,
/// KiB/MiB/GiB or K/M/G = powers of 1024).
pub fn parse_size(s: &str) -> Result<u64, String> {
    let s = s.trim();
    let split = s
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let num: f64 = num
        .parse()
        .map_err(|_| format!("invalid size {s:?}; examples: 500KiB, 100MiB, 2GiB"))?;
    let mult: u64 = match unit.trim().to_lowercase().as_str() {
        "" | "b" => 1,
        "kb" => 1000,
        "mb" => 1000_u64.pow(2),
        "gb" => 1000_u64.pow(3),
        "k" | "kib" => 1024,
        "m" | "mib" => 1024_u64.pow(2),
        "g" | "gib" => 1024_u64.pow(3),
        _ => {
            return Err(format!(
                "unknown size unit {unit:?}; use B, KiB, MiB or GiB"
            ));
        }
    };
    let bytes = num * mult as f64;
    if !(bytes.is_finite() && bytes >= 1.0 && bytes <= u64::MAX as f64) {
        return Err(format!("size {s:?} is out of range"));
    }
    Ok(bytes.round() as u64)
}

/// Format bytes using the largest binary unit that divides them exactly.
pub fn format_size(bytes: u64) -> String {
    for (unit, mult) in [("GiB", 1u64 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)] {
        if bytes >= mult && bytes.is_multiple_of(mult) {
            return format!("{}{unit}", bytes / mult);
        }
    }
    format!("{bytes}B")
}

/// Lexically normalize `.` and `..` components (no filesystem access).
fn normalize_path(p: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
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

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The content of `docs/config.md`.
pub fn markdown() -> String {
    let mut s = String::from(
        "# Configuration\n\n\
         <!-- Generated from src/config/registry.rs; run `GLED_UPDATE_DOCS=1 cargo test config_docs` to update. -->\n\n\
         Set values with `gled config set KEY VALUE` (current workspace) or\n\
         `gled config set --global KEY VALUE` (`$XDG_CONFIG_HOME/gled/config.toml`).\n\n\
         Resolution order, highest first: command-line flag, `GLED_<KEY>` environment variable,\n\
         current workspace, ancestor workspaces (group/instance roots), global file, default.\n\n\
         Durations look like `30s`, `90d`, `7d8h`, `2w`. Sizes look like `500KiB`, `100MiB`, `2GiB`.\n\n\
         | Key | Type | Default | Scope | Env var | Description |\n\
         |-----|------|---------|-------|---------|-------------|\n",
    );
    for k in KEYS {
        let scope = match k.scope {
            Scope::Any => "any",
            Scope::Project => "project",
        };
        s.push_str(&format!(
            "| `{}` | {} | {} | {} | `{}` | {} |\n",
            k.name,
            k.ty.describe(),
            k.default.map_or("unset".into(), |d| format!("`{d}`")),
            scope,
            k.env_var(),
            k.doc
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_sorted_unique_and_defaults_valid() {
        let names: Vec<_> = KEYS.iter().map(|k| k.name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(names, sorted, "KEYS must be sorted and unique");
        for k in KEYS {
            if let Some(d) = k.default {
                let canon = validate(k, d, Path::new("/")).unwrap();
                assert_eq!(canon, d, "default of {} is not canonical", k.name);
            }
        }
    }

    #[test]
    fn validators() {
        let cwd = Path::new("/work/proj");
        let v = |name: &str, raw: &str| validate(get(name).unwrap(), raw, cwd);
        assert_eq!(v("fetch.artifacts", "YES").unwrap(), "true");
        assert_eq!(v("fetch.artifacts", "0").unwrap(), "false");
        assert!(v("fetch.artifacts", "maybe").is_err());
        assert_eq!(v("api.concurrency", " 16 ").unwrap(), "16");
        assert!(v("api.concurrency", "0").is_err());
        assert!(v("api.concurrency", "x").is_err());
        assert_eq!(v("api.timeout", "45s").unwrap(), "45s");
        assert!(v("api.timeout", "soon").is_err());
        assert!(v("api.timeout", "0s").is_err());
        assert_eq!(v("fetch.pipelines.since", "ALL").unwrap(), "all");
        assert_eq!(v("fetch.pipelines.since", "7d8h").unwrap(), "7d8h");
        assert_eq!(v("fetch.max_blob_size", "1gib").unwrap(), "1GiB");
        assert_eq!(v("fetch.max_blob_size", "1536KiB").unwrap(), "1536KiB");
        assert_eq!(v("fetch.max_blob_size", "1000").unwrap(), "1000B");
        assert_eq!(v("fetch.max_blob_size", "2MB").unwrap(), "2000000B");
        assert!(v("fetch.max_blob_size", "10 parsecs").is_err());
        assert_eq!(v("fetch.users", "ALL").unwrap(), "all");
        assert!(v("fetch.users", "some").is_err());
        assert_eq!(v("repo.path", "../src/./app").unwrap(), "/work/src/app");
        assert_eq!(v("repo.path", "/abs").unwrap(), "/abs");
    }

    #[test]
    fn durations() {
        assert_eq!(
            parse_duration("7d8h").unwrap(),
            Duration::from_secs(7 * 86400 + 8 * 3600)
        );
        assert_eq!(
            parse_duration("2w").unwrap(),
            Duration::from_secs(14 * 86400)
        );
    }

    #[test]
    fn suggestions() {
        assert_eq!(suggest("fetch.artifact"), Some("fetch.artifacts"));
        assert_eq!(suggest("repo.pth"), Some("repo.path"));
        assert_eq!(suggest("totally.unrelated.key"), None);
    }

    #[test]
    fn env_var_names() {
        assert_eq!(
            get("fetch.pipelines.since").unwrap().env_var(),
            "GLED_FETCH_PIPELINES_SINCE"
        );
    }

    #[test]
    fn config_docs_up_to_date() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/config.md");
        let expected = markdown();
        if std::env::var_os("GLED_UPDATE_DOCS").is_some() {
            std::fs::write(&path, &expected).unwrap();
        }
        let actual = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            actual, expected,
            "docs/config.md is stale; run `GLED_UPDATE_DOCS=1 cargo test config_docs`"
        );
    }
}
