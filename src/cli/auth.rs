//! `gled auth`: manage and verify the GitLab token (ADR-0003).

use std::io::{BufRead, IsTerminal};

use anyhow::{Context as _, Result};
use clap::{Args, Subcommand};
use serde::Serialize;

use super::Ctx;
use crate::api::endpoints::meta;
use crate::api::models::{Metadata, TokenInfo, User};
use crate::api::version;
use crate::auth::{self, Backend, CredSource};
use crate::config::Config;
use crate::exit::{Exit, ExitError};
use crate::secret::Secret;
use crate::session::{self, Target};
use crate::workspace::{Chain, Workspace};

#[derive(Debug, Subcommand)]
pub enum AuthCmd {
    /// Verify the token and show user, scopes, expiry and GitLab version
    Status(TargetArgs),
    /// Store (or replace) the token for this workspace or host
    Login {
        #[command(flatten)]
        target: TargetArgs,
        /// Read the token from the first line of stdin
        #[arg(long)]
        token_stdin: bool,
        /// Where to store the token (default: the workspace's current backend, else db;
        /// outside a workspace: hosts-file)
        #[arg(long, value_enum)]
        store: Option<Backend>,
    },
    /// Remove the stored token
    Logout(TargetArgs),
}

#[derive(Debug, Args)]
pub struct TargetArgs {
    /// GitLab URL (default: the workspace's instance)
    #[arg(long)]
    pub url: Option<String>,
}

pub fn run(ctx: &Ctx, cmd: AuthCmd) -> Result<Exit> {
    match cmd {
        AuthCmd::Status(t) => status(ctx, t),
        AuthCmd::Login {
            target,
            token_stdin,
            store,
        } => login(ctx, target, token_stdin, store),
        AuthCmd::Logout(t) => logout(ctx, t),
    }
}

/// Resolve which GitLab a command means: `--url`, else the workspace's recorded instance.
fn resolve_target(chain: Option<&Chain>, url: Option<&str>) -> Result<Target> {
    if let Some(u) = url {
        return Ok(Target::from_url(u)?);
    }
    if let Some(chain) = chain {
        for ws in chain.iter() {
            if let Some(t) = Target::from_workspace(ws)? {
                return Ok(t);
            }
        }
    }
    Err(ExitError::usage(
        "no GitLab instance known here; pass --url <gitlab url> (or run `gled init`)",
    )
    .into())
}

#[derive(Debug, Serialize)]
pub struct Verification {
    pub url: String,
    pub version: String,
    pub enterprise: bool,
    pub user: User,
    pub token: Option<TokenInfo>,
    pub can_write: bool,
    pub expires_in_days: Option<i64>,
}

/// Call the server with `token` and check user, token and version.
pub async fn verify(cfg: &Config, target: &Target, token: Secret) -> Result<Verification> {
    let client = session::client(cfg, target, token)?;
    let (md, user, tok) = tokio::join!(
        meta::metadata(&client),
        meta::current_user(&client),
        meta::token_self(&client)
    );
    let user = user?;
    let md: Metadata = md?;
    version::check_supported(&md.version, version::allow_unsupported_from_env())?;
    let tok = tok?;
    let can_write = tok.as_ref().is_none_or(TokenInfo::can_write);
    let expires_in_days = tok
        .as_ref()
        .and_then(|t| t.expires_at.as_deref())
        .and_then(days_until);
    Ok(Verification {
        url: target.display_url().to_string(),
        version: md.version,
        enterprise: md.enterprise,
        user,
        token: tok,
        can_write,
        expires_in_days,
    })
}

fn days_until(date: &str) -> Option<i64> {
    let d: jiff::civil::Date = date.get(..10)?.parse().ok()?;
    let today = jiff::Zoned::now().date();
    Some((d - today).get_days() as i64)
}

/// Store what the server said in the workspace's credentials row.
fn record(ws: &Workspace, target: &Target, v: &Verification) -> Result<()> {
    let store = ws.store()?;
    if store.cred_get(&target.host)?.is_none() {
        return Ok(());
    }
    let scopes = v
        .token
        .as_ref()
        .map(|t| serde_json::to_string(&t.scopes))
        .transpose()?;
    store.cred_set_verification(
        &target.host,
        v.user.id as i64,
        &v.user.username,
        scopes.as_deref(),
        v.token.as_ref().and_then(|t| t.expires_at.as_deref()),
        &jiff::Timestamp::now().to_string(),
    )?;
    Ok(())
}

fn warn_about(v: &Verification) {
    if let Some(days) = v.expires_in_days
        && days < 14
    {
        tracing::warn!(
            "the token expires in {days} day(s); create a new one and run `gled auth login`"
        );
    }
    if !v.can_write {
        tracing::warn!(
            "the token is read-only (no `api` scope): pull works, push/remove/actions will not"
        );
    }
}

fn status(ctx: &Ctx, args: TargetArgs) -> Result<Exit> {
    let chain = ctx.chain()?;
    let cfg = Config::load(chain.as_ref())?;
    let target = resolve_target(chain.as_ref(), args.url.as_deref())?;
    let cred = auth::resolve(chain.as_ref(), &target.host, |k| std::env::var(k).ok())?.ok_or_else(
        || {
            ExitError::new(
                Exit::Error,
                format!(
                    "no token for {}; run `gled auth login` or set GLED_TOKEN",
                    target.host
                ),
            )
        },
    )?;
    let v = ctx.block_on(verify(&cfg, &target, cred.token.clone()))?;
    if let Some(chain) = &chain {
        record(&chain.current, &target, &v)?;
    }
    warn_about(&v);
    if ctx.out.json {
        #[derive(Serialize)]
        struct Out<'a> {
            #[serde(flatten)]
            v: &'a Verification,
            source: &'a CredSource,
        }
        ctx.out.json(&Out {
            v: &v,
            source: &cred.source,
        })?;
        return Ok(Exit::Ok);
    }
    let edition = if v.enterprise { "EE" } else { "CE" };
    let mut lines = vec![
        format!("GitLab:  {} ({} {edition})", v.url, v.version),
        format!(
            "User:    {} ({}), id {}{}",
            v.user.username,
            v.user.name,
            v.user.id,
            if v.user.is_admin == Some(true) {
                ", administrator"
            } else {
                ""
            }
        ),
        format!("Token:   from {}", cred.source),
    ];
    match &v.token {
        Some(t) => {
            lines.push(format!(
                "Scopes:  {}",
                if t.scopes.is_empty() {
                    "(fine-grained)".to_string()
                } else {
                    t.scopes.join(", ")
                }
            ));
            lines.push(match (&t.expires_at, v.expires_in_days) {
                (Some(at), Some(d)) => format!("Expires: {at} ({d} days)"),
                (Some(at), None) => format!("Expires: {at}"),
                _ => "Expires: never".to_string(),
            });
        }
        None => lines.push("Scopes:  unknown (not a personal access token)".into()),
    }
    lines.push(format!(
        "Access:  {}",
        if v.can_write {
            "read + write"
        } else {
            "read only"
        }
    ));
    ctx.out.text(&lines.join("\n"))?;
    Ok(Exit::Ok)
}

fn read_token(ctx: &Ctx, token_stdin: bool, target: &Target) -> Result<Secret> {
    if token_stdin {
        let mut line = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut line)
            .context("cannot read the token from stdin")?;
        let t = Secret::new(line.trim());
        if t.is_empty() {
            return Err(ExitError::usage("stdin did not contain a token").into());
        }
        return Ok(t);
    }
    if ctx.global.no_input || !std::io::stdin().is_terminal() {
        return Err(ExitError::usage(
            "no token given; pass --token-stdin (e.g. `echo $TOKEN | gled auth login --token-stdin`)",
        )
        .into());
    }
    let prompt = format!(
        "Personal access token for {} (scope `api`, or `read_api` for read-only):",
        target.host
    );
    let t = inquire::Password::new(&prompt)
        .without_confirmation()
        .with_display_mode(inquire::PasswordDisplayMode::Masked)
        .prompt()
        .context("token prompt aborted")?;
    Ok(Secret::new(t.trim()))
}

fn login(ctx: &Ctx, args: TargetArgs, token_stdin: bool, store: Option<Backend>) -> Result<Exit> {
    let chain = ctx.chain()?;
    let cfg = Config::load(chain.as_ref())?;
    let target = resolve_target(chain.as_ref(), args.url.as_deref())?;
    let ws = chain.as_ref().map(|c| &c.current);
    let backend = match (store, ws) {
        (Some(b), _) => b,
        (None, Some(ws)) => match ws.store()?.cred_get(&target.host)? {
            Some(row) => match row.backend.parse::<Backend>() {
                Ok(Backend::Inherit) | Err(_) => Backend::Db,
                Ok(b) => b,
            },
            None => Backend::Db,
        },
        (None, None) => Backend::HostsFile,
    };
    if backend == Backend::Keyring
        && let Err(e) = auth::keyring::available()
    {
        return Err(ExitError::usage(format!(
            "the OS keyring is not available here ({e}); use --store db or --store hosts-file"
        ))
        .into());
    }
    let token = read_token(ctx, token_stdin, &target)?;
    let v = ctx.block_on(verify(&cfg, &target, token.clone()))?;
    auth::save(
        ws,
        &target.host,
        target.display_url(),
        backend,
        Some(&token),
    )?;
    if let Some(ws) = ws {
        if Target::from_workspace(ws)?.is_none() {
            target.save_to(ws)?;
        }
        record(ws, &target, &v)?;
    }
    warn_about(&v);
    if ctx.out.json {
        ctx.out.json(&serde_json::json!({
            "url": v.url,
            "user": v.user.username,
            "store": backend,
            "can_write": v.can_write,
        }))?;
    } else {
        ctx.out.text(&format!(
            "Logged in to {} as {} (token stored in {backend})",
            v.url, v.user.username
        ))?;
    }
    Ok(Exit::Ok)
}

fn logout(ctx: &Ctx, args: TargetArgs) -> Result<Exit> {
    let chain = ctx.chain()?;
    let target = resolve_target(chain.as_ref(), args.url.as_deref())?;
    let removed = auth::forget(chain.as_ref().map(|c| &c.current), &target.host)?;
    if ctx.out.json {
        ctx.out
            .json(&serde_json::json!({"host": target.host, "removed_from": removed}))?;
    } else {
        match removed {
            Some(place) => ctx.out.text(&format!(
                "Removed the token for {} from {place}",
                target.host
            ))?,
            None => ctx
                .out
                .text(&format!("No stored token for {}", target.host))?,
        }
    }
    Ok(Exit::Ok)
}
