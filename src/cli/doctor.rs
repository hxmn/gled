//! `gled doctor`: diagnose connectivity, TLS, token and workspace problems.

use anyhow::Result;
use clap::Args;
use serde::Serialize;

use super::Ctx;
use super::auth::verify;
use crate::api::{ApiError, Request};
use crate::auth::{self, Backend};
use crate::config::Config;
use crate::exit::Exit;
use crate::output::table;
use crate::secret::Secret;
use crate::session::{self, Target};
use crate::workspace::{self, Chain};

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// GitLab URL to check (default: the workspace's instance)
    #[arg(long)]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
    Skip,
}

#[derive(Debug, Serialize)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

fn check(name: &'static str, status: Status, detail: impl Into<String>) -> Check {
    Check {
        name,
        status,
        detail: detail.into(),
        hint: None,
    }
}

impl Check {
    fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = Some(h.into());
        self
    }
}

pub fn run(ctx: &Ctx, args: DoctorArgs) -> Result<Exit> {
    let mut checks = vec![check(
        "gled",
        Status::Ok,
        format!("version {}", crate::meta::VERSION),
    )];

    // Workspace
    let chain = match workspace::discover(&ctx.cwd) {
        Ok(Some(chain)) => {
            checks.push(workspace_check(&chain));
            Some(chain)
        }
        Ok(None) => {
            checks.push(check(
                "workspace",
                Status::Skip,
                "not inside a gled workspace",
            ));
            None
        }
        Err(e) => {
            checks.push(check("workspace", Status::Fail, e.to_string()));
            None
        }
    };

    // Config
    let cfg = match Config::load(chain.as_ref()) {
        Ok(cfg) => {
            if cfg.bool("tls.insecure") {
                checks.push(
                    check(
                        "config",
                        Status::Warn,
                        "tls.insecure=true: certificates are not verified",
                    )
                    .hint("use tls.ca_file with your CA bundle instead"),
                );
            } else {
                checks.push(check("config", Status::Ok, "loaded"));
            }
            cfg
        }
        Err(e) => {
            checks.push(check("config", Status::Fail, e.to_string()));
            return finish(ctx, checks);
        }
    };

    // Proxy (informational)
    let proxies: Vec<String> = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "NO_PROXY",
        "no_proxy",
    ]
    .iter()
    .filter_map(|k| {
        std::env::var(k)
            .ok()
            .map(|v| format!("{k}={}", mask_userinfo(&v)))
    })
    .collect();
    checks.push(check(
        "proxy",
        Status::Ok,
        if proxies.is_empty() {
            "no proxy variables set".to_string()
        } else {
            proxies.join(" ")
        },
    ));

    // Instance
    let target = match &args.url {
        Some(u) => Target::from_url(u).map_err(anyhow::Error::from),
        None => chain
            .as_ref()
            .and_then(|c| {
                c.iter()
                    .find_map(|w| Target::from_workspace(w).ok().flatten())
            })
            .ok_or_else(|| anyhow::anyhow!("no GitLab instance known")),
    };
    let target = match target {
        Ok(t) => {
            checks.push(check("instance", Status::Ok, t.display_url()));
            t
        }
        Err(e) => {
            checks.push(
                check("instance", Status::Fail, e.to_string())
                    .hint("pass --url or run `gled init`"),
            );
            return finish(ctx, checks);
        }
    };

    // Reachability + TLS without credentials: 401 means the API answered.
    let probe = session::client(&cfg, &target, Secret::new("gled-doctor-probe"))
        .map_err(anyhow::Error::from)
        .and_then(|c| {
            ctx.block_on(async move { c.send(&Request::get("version")).await })
                .map(|_| ())
                .or_else(|e| match e {
                    ApiError::Unauthorized { .. } | ApiError::Forbidden { .. } => Ok(()),
                    e => Err(e.into()),
                })
        });
    match probe {
        Ok(()) => checks.push(check(
            "connection",
            Status::Ok,
            if target.base_url.scheme() == "https" {
                "HTTPS reachable, TLS certificate verified, GitLab API answers"
            } else {
                "HTTP reachable (no TLS), GitLab API answers"
            },
        )),
        Err(e) => {
            checks.push(check("connection", Status::Fail, format!("{e:#}")));
            return finish(ctx, checks);
        }
    }

    // Token
    let cred = match auth::resolve(chain.as_ref(), &target.host, |k| std::env::var(k).ok()) {
        Ok(Some(c)) => {
            checks.push(check("token", Status::Ok, format!("from {}", c.source)));
            Some(c)
        }
        Ok(None) => {
            checks.push(
                check(
                    "token",
                    Status::Fail,
                    format!("no token for {}", target.host),
                )
                .hint("run `gled auth login` or set GLED_TOKEN"),
            );
            None
        }
        Err(e) => {
            checks.push(check("token", Status::Fail, e.to_string()));
            None
        }
    };

    if let Some(cred) = cred {
        match ctx.block_on(verify(&cfg, &target, cred.token)) {
            Ok(v) => {
                checks.push(check(
                    "gitlab",
                    Status::Ok,
                    format!(
                        "GitLab {} ({})",
                        v.version,
                        if v.enterprise { "EE" } else { "CE" }
                    ),
                ));
                let scopes = v
                    .token
                    .as_ref()
                    .map(|t| t.scopes.join(", "))
                    .unwrap_or_else(|| "unknown".into());
                let mut c = check(
                    "access",
                    if v.can_write {
                        Status::Ok
                    } else {
                        Status::Warn
                    },
                    format!(
                        "user {} · scopes {scopes} · {}",
                        v.user.username,
                        if v.can_write {
                            "read + write"
                        } else {
                            "read only"
                        }
                    ),
                );
                if !v.can_write {
                    c = c.hint("push/remove/actions need a token with the `api` scope");
                }
                checks.push(c);
                match v.expires_in_days {
                    Some(d) if d < 14 => checks.push(
                        check(
                            "expiry",
                            Status::Warn,
                            format!("token expires in {d} day(s)"),
                        )
                        .hint("create a new token and run `gled auth login`"),
                    ),
                    Some(d) => checks.push(check(
                        "expiry",
                        Status::Ok,
                        format!("token expires in {d} days"),
                    )),
                    None => checks.push(check("expiry", Status::Ok, "no expiry reported")),
                }
            }
            Err(e) => checks.push(check("gitlab", Status::Fail, format!("{e:#}"))),
        }
    }

    // Keyring
    let uses_keyring = chain.as_ref().is_some_and(|c| {
        c.iter().any(|w| {
            w.store()
                .ok()
                .and_then(|s| s.cred_get(&target.host).ok().flatten())
                .is_some_and(|r| r.backend == Backend::Keyring.as_str())
        })
    });
    match auth::keyring::available() {
        Ok(()) => checks.push(check("keyring", Status::Ok, "OS keyring available")),
        Err(e) if uses_keyring => checks.push(
            check("keyring", Status::Fail, format!("unavailable: {e}")).hint(
                "this workspace stores its token in the keyring; use `gled auth login --store db`",
            ),
        ),
        Err(e) => checks.push(check(
            "keyring",
            Status::Skip,
            format!("unavailable ({e}); fine unless you choose --store keyring"),
        )),
    }

    finish(ctx, checks)
}

fn workspace_check(chain: &Chain) -> Check {
    let ws = &chain.current;
    let mut detail = format!("{} workspace at {}", ws.kind, ws.root.display());
    if !chain.ancestors.is_empty() {
        detail.push_str(&format!(" (inside {})", chain.ancestors[0].root.display()));
    }
    if let Err(e) = ws.store() {
        return check("workspace", Status::Fail, format!("{detail}: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: std::path::PathBuf| {
            std::fs::metadata(p)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0)
        };
        let (d, f) = (mode(ws.gled_dir()), mode(ws.db_path()));
        if d & 0o077 != 0 || f & 0o077 != 0 {
            return check(
                "workspace",
                Status::Warn,
                format!("{detail}; .gled is {d:o}, gled.db is {f:o}"),
            )
            .hint(format!(
                "chmod 700 {} && chmod 600 {}",
                ws.gled_dir().display(),
                ws.db_path().display()
            ));
        }
    }
    check("workspace", Status::Ok, detail)
}

/// `http://user:pass@proxy:3128` -> `http://***@proxy:3128`.
fn mask_userinfo(v: &str) -> String {
    match (v.find("://"), v.rfind('@')) {
        (Some(s), Some(at)) if at > s => format!("{}***{}", &v[..s + 3], &v[at..]),
        _ => v.to_string(),
    }
}

fn finish(ctx: &Ctx, checks: Vec<Check>) -> Result<Exit> {
    let failed = checks.iter().any(|c| c.status == Status::Fail);
    if ctx.out.json {
        ctx.out.json(&checks)?;
    } else {
        let rows: Vec<Vec<String>> = checks
            .iter()
            .map(|c| {
                let status = match c.status {
                    Status::Ok => "ok",
                    Status::Warn => "WARN",
                    Status::Fail => "FAIL",
                    Status::Skip => "skip",
                };
                let mut detail = c.detail.clone();
                if let Some(h) = &c.hint {
                    detail.push_str(&format!("  → {h}"));
                }
                vec![status.to_string(), c.name.to_string(), detail]
            })
            .collect();
        ctx.out
            .text(&table(&["STATUS", "CHECK", "DETAIL"], &rows))?;
    }
    Ok(if failed { Exit::Error } else { Exit::Ok })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_proxy_credentials() {
        assert_eq!(
            mask_userinfo("http://u:p@proxy:3128"),
            "http://***@proxy:3128"
        );
        assert_eq!(mask_userinfo("http://proxy:3128"), "http://proxy:3128");
    }
}
