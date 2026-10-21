//! API client behavior against a mock GitLab (plan 0004).

use std::time::{Duration, Instant};

use gled::api::retry::RetryPolicy;
use gled::api::{ApiError, Client, ClientOptions, Request};
use gled::secret::Secret;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client(server: &MockServer, concurrency: usize) -> Client {
    let mut opts = ClientOptions::new(server.uri(), Secret::new("glpat-test"));
    opts.concurrency = concurrency;
    opts.retry = RetryPolicy {
        max_attempts: 4,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
    };
    Client::new(opts).unwrap()
}

#[tokio::test]
async fn sends_bearer_token_and_user_agent() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .and(header("authorization", "Bearer glpat-test"))
        .and(header(
            "user-agent",
            concat!("gled/", env!("CARGO_PKG_VERSION")),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": 1, "username": "root"})),
        )
        .expect(1)
        .mount(&server)
        .await;
    let v: Value = client(&server, 2)
        .get_json(Request::get("user"))
        .await
        .unwrap();
    assert_eq!(v["username"], "root");
}

#[tokio::test]
async fn offset_pagination_follows_x_next_page() {
    let server = MockServer::start().await;
    for (page, next, ids) in [
        ("1", "2", vec![1, 2]),
        ("2", "3", vec![3, 4]),
        ("3", "", vec![5]),
    ] {
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/7/issues"))
            .and(query_param("page", page))
            .and(query_param("per_page", "100"))
            .and(query_param("state", "all"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("x-next-page", next)
                    .set_body_json(ids.iter().map(|i| json!({"id": i})).collect::<Vec<_>>()),
            )
            .expect(1)
            .mount(&server)
            .await;
    }
    let all = client(&server, 2)
        .pager(
            Request::get("projects/7/issues")
                .query("state", "all")
                .query("page", 1),
        )
        .all()
        .await
        .unwrap();
    let ids: Vec<_> = all.iter().map(|v| v["id"].as_i64().unwrap()).collect();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
}

#[tokio::test]
async fn keyset_pagination_follows_link_header() {
    let server = MockServer::start().await;
    let next = format!(
        "<{}/api/v4/projects?pagination=keyset&per_page=100&order_by=id&sort=asc&id_after=2>; rel=\"next\"",
        server.uri()
    );
    Mock::given(method("GET"))
        .and(path("/api/v4/projects"))
        .and(query_param("id_after", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"id": 3}])))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects"))
        .and(query_param("pagination", "keyset"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", next.as_str())
                .set_body_json(json!([{"id": 1}, {"id": 2}])),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let all = client(&server, 2)
        .pager(
            Request::get("projects")
                .query("pagination", "keyset")
                .query("order_by", "id")
                .query("sort", "asc"),
        )
        .all()
        .await
        .unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[2]["id"], 3);
}

#[tokio::test]
async fn retries_429_honoring_retry_after() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/metadata"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/metadata"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"version": "18.11.0"})))
        .expect(1)
        .mount(&server)
        .await;
    let started = Instant::now();
    let v: Value = client(&server, 2)
        .get_json(Request::get("metadata"))
        .await
        .unwrap();
    assert_eq!(v["version"], "18.11.0");
    assert!(started.elapsed() >= Duration::from_millis(950));
}

#[tokio::test]
async fn retries_503_for_get_but_not_post() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/flaky"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/flaky"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/create"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"message": "busy"})))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server, 2);
    let v: Value = c.get_json(Request::get("flaky")).await.unwrap();
    assert_eq!(v["ok"], true);
    let err = c
        .send(&Request::post("create").json(json!({"title": "x"})))
        .await
        .unwrap_err();
    assert_eq!(err.status().map(|s| s.as_u16()), Some(503));
    assert!(err.to_string().contains("busy"), "{err}");
}

#[tokio::test]
async fn gives_up_after_max_attempts_on_429() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .expect(4)
        .mount(&server)
        .await;
    let err = client(&server, 2)
        .send(&Request::get("anything"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, ApiError::RateLimited { attempts: 4, .. }),
        "{err}"
    );
}

#[tokio::test]
async fn maps_auth_errors_with_hints() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"message": "401 Unauthorized"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v4/projects/1"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header(
                    "www-authenticate",
                    r#"Bearer realm="GitLab", error="insufficient_scope", scope="api""#,
                )
                .set_body_json(json!({"error": "insufficient_scope"})),
        )
        .mount(&server)
        .await;
    let c = client(&server, 2);
    let e = c.send(&Request::get("user")).await.unwrap_err();
    assert!(matches!(e, ApiError::Unauthorized { .. }));
    assert!(e.to_string().contains("gled auth login"));
    let e = c.send(&Request::put("projects/1")).await.unwrap_err();
    assert!(e.to_string().contains("required scope: api"), "{e}");
}

#[tokio::test]
async fn non_json_success_is_a_decode_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>login</html>"))
        .mount(&server)
        .await;
    let e = client(&server, 2)
        .send(&Request::get("user"))
        .await
        .unwrap_err();
    assert!(
        e.to_string().contains("is the URL a GitLab instance"),
        "{e}"
    );
}

#[tokio::test]
async fn concurrency_is_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(200))
                .set_body_json(json!({})),
        )
        .mount(&server)
        .await;
    let c = client(&server, 2);
    let started = Instant::now();
    let mut set = tokio::task::JoinSet::new();
    for i in 0..6 {
        let c = c.clone();
        set.spawn(async move { c.send(&Request::get(format!("item/{i}"))).await });
    }
    while let Some(r) = set.join_next().await {
        r.unwrap().unwrap();
    }
    // 6 requests, 2 at a time, 200 ms each => at least 3 rounds.
    assert!(
        started.elapsed() >= Duration::from_millis(580),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn token_is_not_forwarded_on_cross_host_redirect() {
    let origin = MockServer::start().await;
    let cdn = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/2/artifacts"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/blob", cdn.uri()).as_str()),
        )
        .mount(&origin)
        .await;
    Mock::given(method("GET"))
        .and(path("/blob"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": 1})))
        .mount(&cdn)
        .await;
    client(&origin, 2)
        .send(&Request::get("projects/1/jobs/2/artifacts"))
        .await
        .unwrap();
    let reqs = cdn.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    assert!(
        !reqs[0].headers.contains_key("authorization"),
        "token leaked to another host"
    );
    assert!(!reqs[0].headers.contains_key("private-token"));
}

#[tokio::test]
async fn slows_down_when_rate_limit_is_nearly_exhausted() {
    let server = MockServer::start().await;
    let reset = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 2)
    .to_string();
    Mock::given(method("GET"))
        .and(path("/api/v4/first"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("ratelimit-limit", "2000")
                .insert_header("ratelimit-remaining", "0")
                .insert_header("ratelimit-reset", reset.as_str())
                .set_body_json(json!({})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/second"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;
    let c = client(&server, 2);
    c.send(&Request::get("first")).await.unwrap();
    let started = Instant::now();
    c.send(&Request::get("second")).await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn error_messages_are_concise() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/user"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"message": "401 Unauthorized"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/html"))
        .respond_with(
            ResponseTemplate::new(404).set_body_string("<!doctype html><html>nope</html>"),
        )
        .mount(&server)
        .await;
    let c = client(&server, 2);
    let e = c.send(&Request::get("user")).await.unwrap_err().to_string();
    assert!(e.contains(": 401 Unauthorized. The token"), "{e}");
    assert!(!e.contains("401 Unauthorized: 401"), "{e}");
    let e = c.send(&Request::get("html")).await.unwrap_err().to_string();
    assert!(e.contains("HTML page instead of the GitLab API"), "{e}");
    assert!(!e.contains("<!doctype"), "{e}");
}
