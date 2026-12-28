//! Shared plumbing for per-project commands (list/view/actions).

use anyhow::Result;

use super::CommandContext;
use crate::api::endpoints::meta;
use crate::api::{Client, Request, version};
use crate::auth;
use crate::config::Config;
use crate::doc::build::BuildOptions;
use crate::exit::{Exit, ExitError};
use crate::session::{self, Target};
use crate::store::Store;
use crate::ui;
use crate::workspace::{Chain, Kind, Workspace};

/// The current project workspace (no network).
pub struct Local {
    pub chain: Chain,
    pub workspace: Workspace,
    pub store: Store,
    pub config: Config,
    pub project_id: u64,
}

impl Local {
    pub fn open(cx: &CommandContext) -> Result<Self> {
        let chain = cx.require_chain()?;
        let ws = chain.current.clone();
        if ws.kind != Kind::Project {
            return Err(ExitError::usage(format!(
                "{} is a {} workspace; run this inside a project workspace",
                ws.root.display(),
                ws.kind
            ))
            .into());
        }
        let store = ws.store()?;
        let pid = store
            .meta("project_id")?
            .and_then(|p| p.parse().ok())
            .ok_or_else(|| {
                ExitError::usage("this workspace has no project id; re-run `gled init`")
            })?;
        let cfg = Config::load(Some(&chain))?;
        Ok(Self {
            chain,
            workspace: ws,
            store,
            config: cfg,
            project_id: pid,
        })
    }

    pub fn build_options(&self) -> BuildOptions {
        BuildOptions {
            system_notes: self.config.bool("render.system_notes"),
        }
    }

    /// Bring files in line with the DB after an action (local edits are merged).
    pub fn rematerialize(&self) -> Result<()> {
        let r = crate::files::materialize(
            &self.workspace.root,
            &self.store,
            Kind::Project,
            self.build_options(),
        )?;
        for w in &r.warnings {
            tracing::warn!("{w}");
        }
        Ok(())
    }

    /// The local git checkout configured in `repo.path`, if any.
    pub fn repo(&self) -> Option<crate::git::Repo> {
        let path = self.config.path("repo.path")?;
        crate::git::Repo::open(&path).ok()
    }
}

/// A project workspace plus an API client.
pub struct Remote {
    pub local: Local,
    pub client: Client,
    pub version: version::GitlabVersion,
}

impl Remote {
    pub fn open(cx: &CommandContext) -> Result<Self> {
        let local = Local::open(cx)?;
        let target = local
            .chain
            .iter()
            .find_map(|w| Target::from_workspace(w).ok().flatten())
            .ok_or_else(|| {
                ExitError::usage("this workspace has no GitLab URL; re-run `gled init`")
            })?;
        let cred = auth::resolve(Some(&local.chain), &target.host, |k| std::env::var(k).ok())?
            .ok_or_else(|| {
                ExitError::new(
                    Exit::Error,
                    format!("no token for {}; run `gled auth login`", target.host),
                )
            })?;
        let client = session::client(&local.config, &target, cred.token)?;
        let (md, tok) =
            cx.block_on(async { tokio::join!(meta::metadata(&client), meta::token_self(&client)) });
        let version =
            version::check_supported(&md?.version, version::allow_unsupported_from_env())?;
        if let Some(t) = tok?
            && !t.can_write()
        {
            return Err(ExitError::new(
                Exit::Error,
                "the token is read-only (no `api` scope); create a token with `api` and run `gled auth login`",
            )
            .into());
        }
        Ok(Self {
            local,
            client,
            version,
        })
    }

    pub fn log(&self, command: &str, entity: &str, request: &Request, result: &str) {
        let _ = self.local.store.connection().execute(
            "INSERT INTO oplog (at, command, entity, request, result) VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![
                jiff::Timestamp::now().to_string(),
                command,
                entity,
                request.method.to_string(),
                result
            ],
        );
    }
}

/// ADR-0009: ask on a TTY, accept `--yes`, otherwise refuse with exit 3.
pub fn confirm(cx: &CommandContext, summary: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    if ui::interactive(cx.global.no_input) {
        if ui::confirm(&format!("{summary}?"), false)? {
            return Ok(());
        }
        return Err(ExitError::new(Exit::Error, "aborted; nothing was changed").into());
    }
    Err(ExitError::new(
        Exit::ConfirmationRequired,
        format!("{summary}: confirmation required; re-run with --yes"),
    )
    .into())
}

/// What to refresh after an action.
pub enum After {
    Item(crate::doc::Kind, i64),
    Pipeline(i64),
    Nothing,
}

/// Confirm, send one request, log it, refresh the affected item, report.
#[allow(clippy::too_many_arguments)]
pub fn act(
    cx: &CommandContext,
    remote: &Remote,
    command: &str,
    entity: &str,
    summary: &str,
    yes: bool,
    action: Request,
    after: After,
) -> Result<serde_json::Value> {
    confirm(cx, summary, yes)?;
    let body = match cx.block_on(remote.client.send(&action)) {
        Ok(resp) => {
            remote.log(command, entity, &action, "ok");
            resp.body
        }
        Err(e) => {
            remote.log(command, entity, &action, &format!("error: {e}"));
            return Err(e.into());
        }
    };
    let refresh = match after {
        After::Item(kind, iid) => cx.block_on(crate::actions::refresh_item(
            &remote.client,
            &remote.local.store,
            remote.local.project_id,
            kind,
            iid,
        )),
        After::Pipeline(id) => cx.block_on(crate::actions::refresh_pipeline(
            &remote.client,
            &remote.local.store,
            remote.local.project_id,
            id,
            remote.version.at_least(19, 2),
        )),
        After::Nothing => Ok(()),
    };
    match refresh {
        Ok(()) => remote.local.rematerialize()?,
        Err(e) => {
            tracing::warn!("done, but refreshing the local copy failed ({e}); run `gled pull`")
        }
    }
    Ok(body)
}
