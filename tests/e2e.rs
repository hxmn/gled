//! End-to-end tests against the throwaway GitLab container (ADR-0011).
//!
//! ```sh
//! scripts/e2e-gitlab.sh up && scripts/e2e-gitlab.sh token
//! GLED_E2E=1 cargo test --test e2e -- --ignored --test-threads=1
//! ```

mod common;

use std::path::PathBuf;

/// URL and token of the e2e instance, or `None` (test skipped) unless GLED_E2E=1.
fn e2e_env() -> Option<(String, String)> {
    if std::env::var("GLED_E2E").map_or(true, |v| v.is_empty() || v == "0") {
        eprintln!("skipping: set GLED_E2E=1 (see tests/e2e.rs)");
        return None;
    }
    let mut url = std::env::var("GLED_E2E_URL").ok();
    let mut token = std::env::var("GLED_E2E_TOKEN").ok();
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/e2e/gitlab.env");
    if let Ok(text) = std::fs::read_to_string(&file) {
        for line in text.lines() {
            match line.split_once('=') {
                Some(("GLED_E2E_URL", v)) if url.is_none() => url = Some(v.to_string()),
                Some(("GLED_E2E_TOKEN", v)) if token.is_none() => token = Some(v.to_string()),
                _ => {}
            }
        }
    }
    match (url, token) {
        (Some(u), Some(t)) => Some((u, t)),
        _ => panic!(
            "GLED_E2E=1 but no URL/token; run scripts/e2e-gitlab.sh up && scripts/e2e-gitlab.sh token"
        ),
    }
}

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn auth_login_and_status() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let ws = tmp.path().join("ws");
    gled::workspace::create(&ws, gled::workspace::Kind::Project).unwrap();

    let out = common::gled(&cfg)
        .arg("-C")
        .arg(&ws)
        .args(["auth", "login", "--url", &url, "--token-stdin"])
        .write_stdin(format!("{token}\n"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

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
    assert!(v["version"].as_str().unwrap().starts_with("18."));
    assert_eq!(v["can_write"], true);
    assert!(
        v["token"]["scopes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "api")
    );
}
