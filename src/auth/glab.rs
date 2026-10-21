//! Read-only import of a token from glab's config (`hosts.<host>.token`). gled never writes it.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

use crate::secret::Secret;

#[derive(Debug, Deserialize)]
struct GlabConfig {
    #[serde(default)]
    hosts: BTreeMap<String, GlabHost>,
}

#[derive(Debug, Deserialize)]
struct GlabHost {
    #[serde(default)]
    token: Option<String>,
}

/// Where glab keeps its config.
pub fn config_path() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    env("GLAB_CONFIG_DIR")
        .map(|d| d.join("config.yml"))
        .or_else(|| env("XDG_CONFIG_HOME").map(|d| d.join("glab-cli").join("config.yml")))
        .or_else(|| env("HOME").map(|d| d.join(".config").join("glab-cli").join("config.yml")))
}

/// The token glab has for `host`, if any.
pub fn token_for(host: &str) -> Option<Secret> {
    let text = std::fs::read_to_string(config_path()?).ok()?;
    parse_token(&text, host)
}

pub fn parse_token(yaml: &str, host: &str) -> Option<Secret> {
    let cfg: GlabConfig = match serde_saphyr::from_str(yaml) {
        Ok(c) => c,
        Err(e) => {
            tracing::debug!("cannot parse glab config: {e}");
            return None;
        }
    };
    let host_only = host.split(':').next().unwrap_or(host);
    cfg.hosts
        .get(host)
        .or_else(|| cfg.hosts.get(host_only))
        .and_then(|h| h.token.as_deref())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(Secret::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_glab_config() {
        let yaml = "git_protocol: ssh\nhosts:\n    gitlab.com:\n        api_protocol: https\n        api_host: gitlab.com\n        token: glpat-abc\n        user: me\n    gl.corp.example:\n        token: \"\"\n";
        assert_eq!(
            parse_token(yaml, "gitlab.com").unwrap().expose(),
            "glpat-abc"
        );
        assert!(parse_token(yaml, "gl.corp.example").is_none());
        assert!(parse_token(yaml, "other").is_none());
        assert!(parse_token("not: [valid", "gitlab.com").is_none());
    }
}
