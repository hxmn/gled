//! Glue between workspace, config, credentials and the API client.

use url::Url;

use crate::api::{self, Client, ClientOptions};
use crate::config::Config;
use crate::secret::Secret;
use crate::workspace::Workspace;

/// The GitLab instance a command talks to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Normalized web URL (no trailing slash in display).
    pub base_url: Url,
    /// `host[:port]`, the credentials key.
    pub host: String,
}

impl Target {
    pub fn from_url(input: &str) -> Result<Self, api::ApiError> {
        let base_url = api::normalize_base_url(input)?;
        let host = api::host_key(&base_url);
        Ok(Self { base_url, host })
    }

    /// The instance a workspace is bound to (`meta.base_url`), if recorded.
    pub fn from_workspace(ws: &Workspace) -> anyhow::Result<Option<Self>> {
        let store = ws.store()?;
        match store.meta_get("base_url")? {
            Some(url) => Ok(Some(Self::from_url(&url)?)),
            None => Ok(None),
        }
    }

    /// Record this instance as the workspace's GitLab.
    pub fn save_to(&self, ws: &Workspace) -> anyhow::Result<()> {
        let store = ws.store()?;
        store.meta_set("base_url", self.display_url())?;
        store.meta_set("host", &self.host)?;
        Ok(())
    }

    /// The base URL without a trailing slash, for display and storage.
    pub fn display_url(&self) -> &str {
        self.base_url.as_str().trim_end_matches('/')
    }
}

/// Client options from the effective config (api.*, tls.*).
pub fn client_options(cfg: &Config, target: &Target, token: Secret) -> ClientOptions {
    let mut opts = ClientOptions::new(target.display_url(), token);
    opts.concurrency = cfg.int("api.concurrency").clamp(1, 64) as usize;
    if let Some(t) = cfg.duration("api.timeout") {
        opts.timeout = t;
    }
    opts.ca_file = cfg.path("tls.ca_file");
    opts.insecure = cfg.bool("tls.insecure");
    opts
}

pub fn client(cfg: &Config, target: &Target, token: Secret) -> Result<Client, api::ApiError> {
    Client::new(client_options(cfg, target, token))
}

/// The verified username of the token user for `host`, from the nearest workspace that has it.
pub fn username(chain: &crate::workspace::Chain, host: &str) -> Option<String> {
    chain
        .iter()
        .find_map(|w| w.store().ok()?.cred_get(host).ok()??.username)
}
