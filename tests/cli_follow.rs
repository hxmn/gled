//! `gled follow` against a mock GitLab serving the captured fixtures (PLAN-0015).

mod harness;

use std::collections::HashSet;

use harness::{fixture, fixture_workspace, gled, mock_gitlab_with, mount_fixtures};
use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

fn mount(
    server: &wiremock::MockServer,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + '_>> {
    Box::pin(async move {
        let all = fixture("events_all.json");
        let older: Vec<Value> = all.as_array().unwrap()[3..].to_vec();
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/events"))
            .respond_with(ResponseTemplate::new(200).set_body_json(older))
            .up_to_n_times(1)
            .with_priority(2)
            .mount(server)
            .await;
        mount_fixtures(server).await;
    })
}

fn ndjson(out: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(out)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not JSON ({e}): {l}")))
        .collect()
}

fn follow(config: &std::path::Path, workspace: &std::path::Path, extra: &[&str]) -> Vec<Value> {
    let out = gled(config)
        .current_dir(workspace)
        .args([
            "follow",
            "--json",
            "--interval",
            "2s",
            "--for",
            "5s",
            "--since",
            "3650d",
        ])
        .args(extra)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    ndjson(&out.stdout)
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_backlog_then_new_events() {
    let server = mock_gitlab_with(mount).await;
    let (cfg, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fixture_workspace(dir.path(), &server.uri());
    let events = follow(cfg.path(), dir.path(), &["--no-write"]);

    let kinds: HashSet<&str> = events.iter().filter_map(|e| e["kind"].as_str()).collect();
    for k in ["mr", "issue", "comment", "pipeline", "job", "push"] {
        assert!(kinds.contains(k), "no {k} event in {kinds:?}");
    }
    let feed: Vec<&str> = events
        .iter()
        .filter_map(|e| e["key"].as_str())
        .filter(|k| k.starts_with("ev:"))
        .collect();
    let unique: HashSet<_> = feed.iter().collect();
    assert_eq!(unique.len(), feed.len(), "duplicate feed events");
    let all = fixture("events_all.json");
    let newest: Vec<String> = all.as_array().unwrap()[..3]
        .iter()
        .map(|e| format!("ev:{}", e["id"]))
        .collect();
    let tail: HashSet<String> = feed[feed.len() - 3..]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for k in &newest {
        assert!(
            tail.contains(k),
            "{k} should arrive in a later poll, got tail {tail:?}"
        );
    }
    for e in &events {
        for f in ["key", "at", "kind", "state", "project", "summary"] {
            assert!(!e[f].is_null(), "{f} missing in {e}");
        }
    }
    let store = gled::workspace::open(dir.path()).unwrap().store().unwrap();
    let n: i64 = store
        .connection()
        .query_row("SELECT count(*) FROM pipelines", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0, "--no-write must not persist");
}

#[tokio::test(flavor = "multi_thread")]
async fn filtered_events_are_still_stored() {
    let server = mock_gitlab_with(mount).await;
    let (cfg, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fixture_workspace(dir.path(), &server.uri());
    let events = follow(cfg.path(), dir.path(), &["--only", "jobs,pipeline"]);
    assert!(!events.is_empty());
    for e in &events {
        let k = e["kind"].as_str().unwrap();
        assert!(k == "job" || k == "pipeline", "unexpected {k}");
        if k == "job" {
            assert!(e["job_id"].is_i64() && e["pipeline_id"].is_i64(), "{e}");
        }
    }
    let store = gled::workspace::open(dir.path()).unwrap().store().unwrap();
    let (p, j): (i64, i64) = store
        .connection()
        .query_row(
            "SELECT (SELECT count(*) FROM pipelines), (SELECT count(*) FROM jobs)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert!(
        p > 0 && j > 0,
        "pipelines {p}, jobs {j} should be persisted"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_kinds_are_missing_from_line_output() {
    let server = mock_gitlab_with(mount).await;
    let (cfg, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fixture_workspace(dir.path(), &server.uri());
    let out = gled(cfg.path())
        .current_dir(dir.path())
        .args([
            "follow",
            "--interval",
            "2s",
            "--for",
            "3s",
            "--since",
            "3650d",
            "--no-write",
        ])
        .args(["--hide", "push,job,pipeline,comment,other"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(!text.is_empty());
    for line in text.lines() {
        let kind = line.split_whitespace().nth(1).unwrap();
        assert!(
            ["mr", "issue", "deploy"].contains(&kind),
            "hidden kind shown: {line}"
        );
    }
}

#[test]
fn bad_flags_are_rejected() {
    let cfg = tempfile::tempdir().unwrap();
    for args in [
        &["follow", "--interval", "1s"][..],
        &["follow", "--only", "bogus"],
        &["follow", "--only", "mr", "--hide", "job"],
    ] {
        gled(cfg.path()).args(args).assert().code(2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn group_root_uses_the_instance_feed() {
    let server = mock_gitlab_with(mount).await;
    let (cfg, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let root = gled::workspace::create(dir.path(), gled::workspace::Kind::Group).unwrap();
    let target = gled::session::Target::from_url(&server.uri()).unwrap();
    target.save_to(&root).unwrap();
    let store = root.store().unwrap();
    store.set_meta("group_id", "2").unwrap();
    store.set_meta("group_path", "gled-e2e").unwrap();
    store
        .set_credentials(&target.host, target.display_url(), "db", Some("glpat-good"))
        .unwrap();
    store.index_upsert(&fixture("project.json"), "web").unwrap();
    fixture_workspace(&dir.path().join("web"), &server.uri());

    let events = follow(
        cfg.path(),
        dir.path(),
        &["--no-write", "--only", "push,mr,comment,issue"],
    );
    assert!(!events.is_empty());
    let feed: HashSet<i64> = events
        .iter()
        .filter_map(|e| e["key"].as_str()?.strip_prefix("ev:")?.parse().ok())
        .collect();
    let scope_all: HashSet<i64> = fixture("events_scope_all.json")
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_i64())
        .collect();
    assert!(
        feed.is_subset(&scope_all),
        "group roots read GET /events?scope=all"
    );
    assert!(
        events.iter().all(|e| e["project"] == "gled-e2e/web"),
        "full paths in group scope"
    );
}
