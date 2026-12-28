//! Instance metadata, the current user and token introspection.

use crate::api::models::{Metadata, TokenDetails, User};
use crate::api::{Client, Request, Result};

/// GitLab version and edition. <https://docs.gitlab.com/api/metadata/>
pub async fn metadata(client: &Client) -> Result<Metadata> {
    client.get_json(Request::get("metadata")).await
}

/// The user the token belongs to. <https://docs.gitlab.com/api/users/#retrieve-the-current-user>
pub async fn current_user(client: &Client) -> Result<User> {
    client.get_json(Request::get("user")).await
}

/// Details of the token used for the request (scopes, expiry).
/// <https://docs.gitlab.com/api/personal_access_tokens/>
///
/// Returns `Ok(None)` for tokens that are not personal access tokens (the endpoint answers
/// 401/403/404 for those).
pub async fn token_self(client: &Client) -> Result<Option<TokenDetails>> {
    match client
        .get_json(Request::get("personal_access_tokens/self"))
        .await
    {
        Ok(info) => Ok(Some(info)),
        Err(e) if matches!(e.status().map(|s| s.as_u16()), Some(401 | 403 | 404)) => {
            tracing::debug!("token introspection unavailable: {e}");
            Ok(None)
        }
        Err(e) => Err(e),
    }
}
