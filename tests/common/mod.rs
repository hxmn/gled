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

/// Path of the captured fixtures of gled-e2e/web (`scripts/e2e-gitlab.sh capture`).
pub fn fixtures_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gitlab/web")
}

/// Read a captured fixture by file name.
pub fn fixture(name: &str) -> serde_json::Value {
    let text = std::fs::read_to_string(fixtures_dir().join(name)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Mount every captured fixture of gled-e2e/web (GET, any query) on `server`.
pub async fn mount_fixtures(server: &wiremock::MockServer) {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};
    let manifest = std::fs::read_to_string(fixtures_dir().join("manifest.tsv")).unwrap();
    // The default pipeline listing excludes child pipelines; the fixture project has none.
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/pipelines"))
        .and(query_param("source", "parent_pipeline"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .with_priority(1)
        .mount(server)
        .await;
    // `pull` asks for comment events only; `follow` reads the whole feed.
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/events"))
        .and(query_param("action", "commented"))
        .respond_with(ResponseTemplate::new(200).set_body_json(fixture("events_commented.json")))
        .with_priority(1)
        .mount(server)
        .await;
    for line in manifest.lines() {
        let Some((api_path, file)) = line.split_once('\t') else {
            continue;
        };
        Mock::given(method("GET"))
            .and(path(format!("/api/v4/{api_path}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(fixture(file)))
            .with_priority(5)
            .mount(server)
            .await;
    }
}

/// Create a project workspace for fixture project 1 bound to `base_url` with token `glpat-good`.
pub fn fixture_workspace(dir: &std::path::Path, base_url: &str) -> gled::workspace::Workspace {
    let ws = gled::workspace::create(dir, gled::workspace::Kind::Project).unwrap();
    let target = gled::session::Target::from_url(base_url).unwrap();
    target.save_to(&ws).unwrap();
    let store = ws.store().unwrap();
    store.meta_set("project_id", "1").unwrap();
    store.meta_set("project_path", "gled-e2e/web").unwrap();
    store
        .cred_set(&target.host, target.display_url(), "db", Some("glpat-good"))
        .unwrap();
    store
        .cred_set_verification(
            &target.host,
            1,
            "root",
            Some("[\"api\"]"),
            None,
            "2026-10-21T00:00:00Z",
        )
        .unwrap();
    ws
}
