//! `gled auth` against a mock GitLab (plan 0004).

mod common;

use gled::workspace::{self, Kind};
use predicates::prelude::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_status_logout_in_workspace() {
    let server = common::mock_gitlab().await;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let ws = tmp.path().join("proj");
    workspace::create(&ws, Kind::Project).unwrap();

    // Wrong token is rejected and nothing is stored.
    common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["auth", "login", "--url", &server.uri(), "--token-stdin"])
        .write_stdin("glpat-bad\n")
        .assert()
        .code(1)
        .stderr(predicate::str::contains("401"));

    common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["auth", "login", "--url", &server.uri(), "--token-stdin"])
        .write_stdin("glpat-good\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("as root (token stored in db)"));

    // The workspace now knows its instance: no --url needed.
    let out = common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["--json", "auth", "status"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["user"]["username"], "root");
    assert_eq!(v["version"], "18.11.0");
    assert_eq!(v["can_write"], true);
    assert_eq!(v["source"]["kind"], "db");
    assert!(!String::from_utf8_lossy(&out.stdout).contains("glpat-good"));

    let store = gled::store::Store::open(&ws.join(".gled/gled.db")).unwrap();
    let host = format!("127.0.0.1:{}", server.address().port());
    let row = store.cred_get(&host).unwrap().unwrap();
    assert_eq!(row.username.as_deref(), Some("root"));
    assert!(row.verified_at.is_some());

    common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["auth", "status"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Scopes:  api, read_user"))
        .stdout(predicate::str::contains("Access:  read + write"));

    // Env token overrides the stored one.
    common::gled(&cfg)
        .env("GLED_TOKEN", "glpat-bad")
        .arg("-C")
        .arg(&ws)
        .args(["auth", "status"])
        .assert()
        .code(1);

    common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["auth", "logout"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Removed the token"));
    common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["auth", "status"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("no token for"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn login_outside_workspace_uses_hosts_file() {
    let server = common::mock_gitlab().await;
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    common::gled(&cfg)
        .arg("-C")
        .arg(tmp.path())
        .args(["auth", "login", "--url", &server.uri(), "--token-stdin"])
        .write_stdin("glpat-good\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("hosts-file"));
    let hosts = std::fs::read_to_string(cfg.join("hosts.toml")).unwrap();
    assert!(hosts.contains("glpat-good"));
    common::gled(&cfg)
        .arg("-C")
        .arg(tmp.path())
        .args(["auth", "status", "--url", &server.uri()])
        .assert()
        .success()
        .stdout(predicate::str::contains("hosts file"));
}

#[test]
fn login_without_token_source_is_usage_error() {
    let tmp = tempfile::tempdir().unwrap();
    common::gled(&tmp.path().join("cfg"))
        .arg("-C")
        .arg(tmp.path())
        .args([
            "--no-input",
            "auth",
            "login",
            "--url",
            "https://gitlab.invalid",
        ])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--token-stdin"));
}

#[test]
fn status_without_instance_is_usage_error() {
    let tmp = tempfile::tempdir().unwrap();
    common::gled(&tmp.path().join("cfg"))
        .arg("-C")
        .arg(tmp.path())
        .args(["auth", "status"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--url"));
}
