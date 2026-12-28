//! Lenient typed views of GitLab API objects. Unknown fields are ignored; the raw JSON is kept
//! separately wherever it is stored.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// `GET /metadata` (<https://docs.gitlab.com/api/metadata/>).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Metadata {
    pub version: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub enterprise: bool,
}

/// `GET /user` (<https://docs.gitlab.com/api/users/>).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: u64,
    pub username: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub is_admin: Option<bool>,
    #[serde(default)]
    pub web_url: Option<String>,
}

/// `GET /personal_access_tokens/self` (<https://docs.gitlab.com/api/personal_access_tokens/>).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenDetails {
    #[serde(default)]
    pub id: Option<u64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Fine-grained tokens (GitLab 19.2+) carry permissions here and may have empty `scopes`.
    #[serde(default)]
    pub granular_scopes: Option<Value>,
    #[serde(default)]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub revoked: Option<bool>,
}

impl TokenDetails {
    fn has_granular(&self) -> bool {
        match &self.granular_scopes {
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Object(o)) => !o.is_empty(),
            _ => false,
        }
    }

    /// Whether the token can write (push, remove, actions).
    pub fn can_write(&self) -> bool {
        self.scopes.iter().any(|s| s == "api") || self.has_granular()
    }

    /// Whether the token can read the API at all.
    pub fn can_read(&self) -> bool {
        self.can_write() || self.scopes.iter().any(|s| s == "read_api")
    }
}

/// Namespace embedded in a project.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Namespace {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub full_path: String,
    #[serde(default)]
    pub kind: Option<String>,
}

/// A project (<https://docs.gitlab.com/api/projects/>).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    pub path_with_namespace: String,
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default)]
    pub web_url: Option<String>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub visibility: Option<String>,
    #[serde(default)]
    pub namespace: Namespace,
}

/// A group (<https://docs.gitlab.com/api/groups/>).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub path: String,
    pub full_path: String,
    #[serde(default)]
    pub web_url: Option<String>,
    #[serde(default)]
    pub parent_id: Option<u64>,
}

/// Deserialize a typed view of a raw API object.
pub fn typed<T: serde::de::DeserializeOwned>(value: &Value) -> Result<T, String> {
    T::deserialize(value).map_err(|e| e.to_string())
}
