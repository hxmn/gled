//! Helpers shared by integration tests.
#![allow(dead_code)]

use std::path::Path;

use assert_cmd::Command;

/// A `gled` command isolated from the developer's environment: global config under `config_dir`,
/// no color, no GLED_* overrides.
pub fn gled(config_dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("gled").unwrap();
    for (k, _) in std::env::vars() {
        if k.starts_with("GLED_") || k == "GITLAB_TOKEN" {
            cmd.env_remove(k);
        }
    }
    cmd.env("GLED_CONFIG_DIR", config_dir)
        .env("NO_COLOR", "1")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}

/// A mock GitLab answering the identity endpoints for token `glpat-good` (version 18.11.0).
pub async fn mock_gitlab() -> wiremock::MockServer {
    mock_gitlab_with(|_| Box::pin(async {})).await
}

type MountFn = for<'a> fn(
    &'a wiremock::MockServer,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + 'a>>;

/// Like [`mock_gitlab`], with extra mocks mounted by `extra` before the catch-all 401.
pub async fn mock_gitlab_with(extra: MountFn) -> wiremock::MockServer {
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let good = || header("authorization", "Bearer glpat-good");
    Mock::given(method("GET"))
        .and(path("/api/v4/metadata"))
        .and(good())
        .respond_with(
            ResponseTemplate::new(200).set_body_json(
                json!({"version": "18.11.0", "revision": "abc", "enterprise": false}),
            ),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .and(good())
        .respond_with(ResponseTemplate::new(200).set_body_json(
            json!({"id": 1, "username": "root", "name": "Administrator", "is_admin": true}),
        ))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/personal_access_tokens/self"))
        .and(good())
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 5, "name": "gled", "scopes": ["api", "read_user"],
            "expires_at": "2099-01-01", "active": true, "revoked": false
        })))
        .mount(&server)
        .await;
    extra(&server).await;
    // Anything else (wrong token) is unauthorized.
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"message": "401 Unauthorized"})),
        )
        .mount(&server)
        .await;
    server
}
