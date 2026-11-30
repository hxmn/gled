//! End-to-end tests against the throwaway GitLab container (ADR-0011).
//!
//! ```sh
//! scripts/e2e-gitlab.sh up && scripts/e2e-gitlab.sh token
//! GLED_E2E=1 cargo test --test e2e -- --ignored --test-threads=1
//! ```

mod common;

use std::path::PathBuf;

/// The e2e tests share one GitLab project and change it (MR 1, pipelines), so they run one at a
/// time: otherwise freshness checks rightly see each other's changes.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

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
    static SEED: std::sync::Once = std::sync::Once::new();
    SEED.call_once(|| {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/e2e-gitlab.sh");
        for step in ["seed", "runner"] {
            let st = std::process::Command::new(&script)
                .arg(step)
                .status()
                .unwrap();
            assert!(st.success(), "e2e-gitlab.sh {step} failed");
        }
    });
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
    let _serial = serial();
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

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn init_group_and_project() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let run = |args: &[&str]| {
        let out = common::gled(&cfg)
            .arg("-C")
            .arg(tmp.path())
            .arg("--no-input")
            .args(args)
            .write_stdin(format!("{token}\n"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let v = run(&[
        "--json",
        "init",
        "--no-pull",
        "grp",
        "--url",
        &url,
        "--token-stdin",
        "--group",
        "gled-e2e",
    ]);
    let dirs: Vec<_> = v["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["dir"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        dirs,
        ["backend/api", "web"],
        "archived gled-e2e/old must be skipped"
    );
    assert!(tmp.path().join("grp/backend/api/.gled/gled.db").is_file());

    let v = run(&[
        "--json",
        "init",
        "--no-pull",
        "single",
        "--url",
        &url,
        "--token-stdin",
        "--project",
        "gled-e2e/web",
    ]);
    assert_eq!(v["entity"], "gled-e2e/web");

    let out = common::gled(&cfg)
        .arg("-C")
        .arg(tmp.path().join("grp/web"))
        .args(["--json", "doctor"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Call the e2e GitLab API directly (seeding/mutations from tests).
fn api(
    url: &str,
    token: &str,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> serde_json::Value {
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "-sS",
        "-X",
        method,
        "-H",
        &format!("Authorization: Bearer {token}"),
    ])
    .args(["-H", "Content-Type: application/json"]);
    if let Some(b) = body {
        cmd.args(["--data", &b.to_string()]);
    }
    let out = cmd.arg(format!("{url}/api/v4/{path}")).output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null)
}

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn init_with_pull_and_incremental_comment_detection() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let out = common::gled(&cfg)
        .arg("-C")
        .arg(tmp.path())
        .args([
            "--no-input",
            "--json",
            "init",
            "grp",
            "--url",
            &url,
            "--token-stdin",
            "--group",
            "gled-e2e",
        ])
        .write_stdin(format!("{token}\n"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["pull"]["projects"].as_array().unwrap().len(), 2);

    let db = tmp.path().join("grp/web/.gled/gled.db");
    let count = |sql: &str| -> i64 {
        let s = gled::store::Store::open(&db).unwrap();
        s.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    };
    assert!(count("SELECT COUNT(*) FROM merge_requests") >= 4);
    assert!(count("SELECT COUNT(*) FROM issues") >= 3);
    assert!(count("SELECT COUNT(*) FROM wiki_pages") >= 2);
    assert!(count("SELECT COUNT(*) FROM jobs") >= 2);
    assert_eq!(count("SELECT COUNT(value) FROM ci_variables"), 0);

    // Files were materialized and parse back.
    let web = tmp.path().join("grp/web");
    let mr = std::fs::read_dir(web.join("mrs/active"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("1-"))
        .expect("mrs/active/1-*.md");
    let doc =
        gled::doc::parse(gled::doc::Kind::Mr, &std::fs::read_to_string(&mr).unwrap()).unwrap();
    assert_eq!(doc.iid, Some(1));
    assert!(!doc.threads.is_empty());
    assert!(web.join("wiki/home.md").is_file());
    assert!(web.join("labels.yaml").is_file());

    // Right after a pull: nothing local, and the remote check works against real GitLab.
    let out = common::gled(&cfg)
        .arg("-C")
        .arg(&web)
        .args(["--json", "status", "--exit-code"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let st: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(st[0]["remote"].is_object(), "{st:#}");

    // A comment on the merged MR does not bump its updated_at (ADR-0015) but must still arrive.
    let pid = api(&url, &token, "GET", "projects/gled-e2e%2Fweb", None)["id"]
        .as_i64()
        .unwrap();
    let merged = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/merge_requests?state=merged"),
        None,
    );
    let iid = merged[0]["iid"].as_i64().unwrap();
    let marker = format!("e2e late comment {}", std::process::id());
    let note = api(
        &url,
        &token,
        "POST",
        &format!("projects/{pid}/merge_requests/{iid}/notes"),
        Some(serde_json::json!({"body": marker})),
    );
    assert!(note["id"].is_i64(), "{note}");
    let out = common::gled(&cfg)
        .arg("-C")
        .arg(tmp.path().join("grp/web"))
        .args(["--json", "pull"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let s = gled::store::Store::open(&db).unwrap();
    let found: i64 = s
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM notes WHERE body = ?1",
            [&marker],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        found, 1,
        "comment on a merged MR was not picked up by the incremental pull"
    );
}

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn push_round_trip() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let tag = format!("e2e{}", std::process::id());
    let run = |dir: &std::path::Path, args: &[&str]| -> (Option<i32>, String) {
        let out = common::gled(&cfg)
            .arg("-C")
            .arg(dir)
            .arg("--no-input")
            .args(args)
            .write_stdin(format!("{token}\n"))
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), text)
    };
    let (code, out) = run(
        tmp.path(),
        &[
            "init",
            "web",
            "--url",
            &url,
            "--token-stdin",
            "--project",
            "gled-e2e/web",
        ],
    );
    assert_eq!(code, Some(0), "{out}");
    let web = tmp.path().join("web");
    let mr = std::fs::read_dir(web.join("mrs/active"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("1-"))
        .unwrap();
    let mut d =
        gled::doc::parse(gled::doc::Kind::Mr, &std::fs::read_to_string(&mr).unwrap()).unwrap();
    d.labels.push(tag.clone());
    d.new_comments.push(format!("comment {tag}"));
    std::fs::write(&mr, gled::doc::render(&d)).unwrap();
    let (code, out) = run(&web, &["issue", "new", &format!("Issue {tag}")]);
    assert_eq!(code, Some(0), "{out}");
    std::fs::write(web.join(format!("wiki/{tag}.md")), format!("Page {tag}\n")).unwrap();

    let (code, out) = run(&web, &["push", "--yes"]);
    assert_eq!(code, Some(0), "{out}");

    // Verify on the server.
    let pid = api(&url, &token, "GET", "projects/gled-e2e%2Fweb", None)["id"]
        .as_i64()
        .unwrap();
    let m = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/merge_requests/1"),
        None,
    );
    assert!(
        m["labels"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l == &serde_json::json!(tag)),
        "{m}"
    );
    let notes = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/merge_requests/1/notes?per_page=100"),
        None,
    );
    assert!(
        notes
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["body"] == format!("comment {tag}"))
    );
    let issues = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/issues?search={tag}"),
        None,
    );
    let issue_iid = issues[0]["iid"].as_i64().expect("issue created");
    let page = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/wikis/{tag}"),
        None,
    );
    assert_eq!(page["content"], format!("Page {tag}\n"));

    // After the push everything is clean, locally and remotely.
    let (code, out) = run(&web, &["status", "--exit-code"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("up to date"), "{out}");

    // Clean up through gled too: remove the label, close the issue, delete the page.
    let mut d =
        gled::doc::parse(gled::doc::Kind::Mr, &std::fs::read_to_string(&mr).unwrap()).unwrap();
    d.labels.retain(|l| l != &tag);
    std::fs::write(&mr, gled::doc::render(&d)).unwrap();
    let issue_file = std::fs::read_dir(web.join("issues/open"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("{issue_iid}-"))
        })
        .expect("created issue file");
    let text =
        std::fs::read_to_string(&issue_file)
            .unwrap()
            .replacen("state: opened", "state: closed", 1);
    std::fs::write(&issue_file, text).unwrap();
    std::fs::remove_file(web.join(format!("wiki/{tag}.md"))).unwrap();
    let (code, out) = run(&web, &["push", "--yes"]);
    assert_eq!(code, Some(3), "deletion needs --allow-delete: {out}");
    let (code, out) = run(&web, &["push", "--yes", "--allow-delete"]);
    assert_eq!(code, Some(0), "{out}");
    let page = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/wikis/{tag}"),
        None,
    );
    assert!(page.get("slug").is_none(), "page should be gone: {page}");
    assert_eq!(
        api(
            &url,
            &token,
            "GET",
            &format!("projects/{pid}/issues/{issue_iid}"),
            None
        )["state"],
        "closed"
    );
    let (code, out) = run(&web, &["status", "--exit-code", "--offline"]);
    assert_eq!(code, Some(0), "{out}");
}

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn remove_artifacts_and_packages() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let pid = api(&url, &token, "GET", "projects/gled-e2e%2Fweb", None)["id"]
        .as_i64()
        .unwrap();
    // A fresh pipeline with artifacts.
    let p = api(
        &url,
        &token,
        "POST",
        &format!("projects/{pid}/pipeline?ref=main"),
        None,
    );
    let pipeline = p["id"].as_i64().expect("pipeline created");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/e2e-gitlab.sh");
    assert!(
        std::process::Command::new(&script)
            .arg("wait-pipelines")
            .status()
            .unwrap()
            .success()
    );
    let jobs = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/pipelines/{pipeline}/jobs"),
        None,
    );
    let build = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "build")
        .unwrap()
        .clone();
    assert!(
        build["artifacts_file"].is_object(),
        "the build job must have artifacts: {build}"
    );

    // Two versions of a uniquely named generic package.
    let name = format!("e2e-pkg-{}", std::process::id());
    for v in ["1.0.0", "2.0.0"] {
        let st = std::process::Command::new("curl")
            .args([
                "-sS",
                "-X",
                "PUT",
                "-H",
                &format!("Authorization: Bearer {token}"),
                "--data-binary",
                v,
            ])
            .arg(format!(
                "{url}/api/v4/projects/{pid}/packages/generic/{name}/{v}/file.txt"
            ))
            .status()
            .unwrap();
        assert!(st.success());
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    std::thread::sleep(std::time::Duration::from_secs(2));

    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let run = |args: &[&str]| -> (Option<i32>, String) {
        let out = common::gled(&cfg)
            .arg("-C")
            .arg(tmp.path())
            .arg("--no-input")
            .args(args)
            .write_stdin(format!("{token}\n"))
            .output()
            .unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let (code, out) = run(&[
        "init",
        "--no-pull",
        "web",
        "--url",
        &url,
        "--token-stdin",
        "--project",
        "gled-e2e/web",
    ]);
    assert_eq!(code, Some(0), "{out}");
    let web = tmp.path().join("web");
    let web_s = web.to_str().unwrap();

    // --no-keep-latest-per-ref: the fresh pipeline is the latest, so without it there may be
    // nothing to delete (and nothing to refuse) when earlier runs already cleaned up.
    let (code, out) = run(&[
        "-C",
        web_s,
        "remove",
        "artifacts",
        "--older-than",
        "1s",
        "--no-keep-latest-per-ref",
    ]);
    assert_eq!(code, Some(3), "no TTY and no --yes must refuse: {out}");
    let (code, out) = run(&[
        "-C",
        web_s,
        "remove",
        "artifacts",
        "--older-than",
        "1s",
        "--no-keep-latest-per-ref",
        "--yes",
    ]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("deleted"), "{out}");
    let after = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/jobs/{}", build["id"]),
        None,
    );
    assert!(
        after["artifacts_file"].is_null(),
        "artifacts must be gone: {after}"
    );

    // ADR-0018: --all lists every status (each status= request must be accepted) and versionless
    // packages; the newest version stays kept.
    let (code, out) = run(&[
        "-C",
        web_s,
        "--json",
        "remove",
        "packages",
        "--older-than",
        "1s",
        "--name",
        &name,
        "--all",
        "--ref",
        "!no-such-branch",
        "--dry-run",
    ]);
    assert_eq!(code, Some(0), "{out}");
    let preview: serde_json::Value = serde_json::from_str(&out).unwrap();
    let candidates = preview[0]["packages"]["candidates"].as_array().unwrap();
    assert!(!candidates.is_empty(), "{out}");
    assert!(candidates.iter().all(|c| c["status"] == "default"), "{out}");
    assert!(
        candidates.iter().all(|c| c["version"] != "2.0.0"),
        "newest kept: {out}"
    );

    let (code, out) = run(&[
        "-C",
        web_s,
        "remove",
        "packages",
        "--older-than",
        "1s",
        "--name",
        &name,
        "--keep-latest",
        "1",
        "--yes",
    ]);
    assert_eq!(code, Some(0), "{out}");
    let left = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/packages?package_name={name}"),
        None,
    );
    let versions: Vec<&str> = left
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["version"].as_str().unwrap())
        .collect();
    assert_eq!(versions, ["2.0.0"], "{left}");
    let (code, out) = run(&[
        "-C",
        web_s,
        "remove",
        "packages",
        "--older-than",
        "1s",
        "--name",
        &name,
        "--keep-latest",
        "0",
        "--yes",
    ]);
    assert_eq!(code, Some(0), "{out}");
}

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn actions_logs_and_git() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let run = |args: &[&str]| -> (Option<i32>, String) {
        let out = common::gled(&cfg)
            .arg("-C")
            .arg(tmp.path())
            .arg("--no-input")
            .args(args)
            .write_stdin(format!("{token}\n"))
            .output()
            .unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let (code, out) = run(&[
        "init",
        "web",
        "--url",
        &url,
        "--token-stdin",
        "--project",
        "gled-e2e/web",
    ]);
    assert_eq!(code, Some(0), "{out}");
    let w = tmp.path().join("web");
    let w = w.to_str().unwrap();
    let tag = format!("e2e-action-{}", std::process::id());

    let _ = run(&["-C", w, "mr", "unapprove", "1", "--yes"]);
    let (code, out) = run(&["-C", w, "mr", "approve", "1", "--yes"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out) = run(&["-C", w, "mr", "comment", "1", "-m", &tag, "--yes"]);
    assert_eq!(code, Some(0), "{out}");
    let (_, out) = run(&["-C", w, "--json", "mr", "view", "1"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["document"]["meta"]["approvals"]["approved"], true, "{v}");
    assert!(
        v["document"]["threads"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["notes"][0]["body"] == tag.as_str())
    );
    let (code, out) = run(&["-C", w, "issue", "close", "1", "--yes"]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out) = run(&["-C", w, "issue", "reopen", "1", "--yes"]);
    assert_eq!(code, Some(0), "{out}");

    // CI: run a pipeline and follow the build job's log to the end.
    let (code, out) = run(&["-C", w, "--json", "ci", "run", "--yes"]);
    assert_eq!(code, Some(0), "{out}");
    let pipeline = serde_json::from_str::<serde_json::Value>(&out).unwrap()["id"]
        .as_i64()
        .unwrap();
    let pid = api(&url, &token, "GET", "projects/gled-e2e%2Fweb", None)["id"]
        .as_i64()
        .unwrap();
    let jobs = api(
        &url,
        &token,
        "GET",
        &format!("projects/{pid}/pipelines/{pipeline}/jobs"),
        None,
    );
    let build = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == "build")
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let (code, out) = run(&[
        "-C",
        w,
        "job",
        "log",
        &build.to_string(),
        "--follow",
        "--timeout",
        "180s",
    ]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Job succeeded"), "{out}");

    // Git: check out MR 1 in a real clone.
    let clone = tmp.path().join("clone");
    let auth_url = url.replacen("http://", &format!("http://oauth2:{token}@"), 1);
    let st = std::process::Command::new("git")
        .args(["clone", "-q", &format!("{auth_url}/gled-e2e/web.git")])
        .arg(&clone)
        .status()
        .unwrap();
    assert!(st.success());
    let (code, out) = run(&[
        "-C",
        w,
        "config",
        "set",
        "repo.path",
        clone.to_str().unwrap(),
    ]);
    assert_eq!(code, Some(0), "{out}");
    let (code, out) = run(&["-C", w, "mr", "checkout", "1"]);
    assert_eq!(code, Some(0), "{out}");
    let head = std::process::Command::new("git")
        .arg("-C")
        .arg(&clone)
        .args(["branch", "--show-current"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&head.stdout).trim(),
        "feature/login"
    );
}

#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn follow_sees_a_pipeline_finish() {
    follow_pipeline(&["--interval", "2s"], 200);
}

/// With a 60 s interval only WebSocket wake-ups can show the pipeline finishing within 45 s.
#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn follow_websocket_wakes_up() {
    follow_pipeline(&["--interval", "60s", "--websocket"], 45);
}

/// Follow in the background, start a pipeline, and expect its success within `limit` seconds.
fn follow_pipeline(extra: &[&str], limit: u64) {
    use std::io::BufRead;
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let run = |args: &[&str]| -> (Option<i32>, String) {
        let out = common::gled(&cfg)
            .arg("-C")
            .arg(tmp.path())
            .arg("--no-input")
            .args(args)
            .write_stdin(format!("{token}\n"))
            .output()
            .unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let (code, out) = run(&[
        "init",
        "web",
        "--no-pull",
        "--url",
        &url,
        "--token-stdin",
        "--project",
        "gled-e2e/web",
    ]);
    assert_eq!(code, Some(0), "{out}");
    let w = tmp.path().join("web");

    // Follow in the background, then start a pipeline.
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_gled"));
    for (k, _) in std::env::vars() {
        if k.starts_with("GLED_") || k == "GITLAB_TOKEN" {
            cmd.env_remove(k);
        }
    }
    let mut child = cmd
        .env("GLED_CONFIG_DIR", &cfg)
        .env("NO_COLOR", "1")
        .arg("-C")
        .arg(&w)
        .args(["follow", "--json", "--since", "1m", "--for", "240s"])
        .args(extra)
        .args(["--only", "pipeline,job", "--no-write"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    std::thread::sleep(std::time::Duration::from_secs(3));
    let w = w.to_str().unwrap();
    let (code, out) = run(&["-C", w, "--json", "ci", "run", "--yes"]);
    assert_eq!(code, Some(0), "{out}");
    let pipeline = serde_json::from_str::<serde_json::Value>(&out).unwrap()["id"]
        .as_i64()
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(limit);
    let mut seen = Vec::new();
    let mut job_ok = false;
    let finished = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let Ok(line) = rx.recv_timeout(left) else {
            break false;
        };
        let e: serde_json::Value = serde_json::from_str(&line).unwrap();
        if e["pipeline_id"] == pipeline {
            seen.push(format!("{} {} {}", e["kind"], e["state"], e["summary"]));
            job_ok |= e["kind"] == "job" && e["state"] == "ok";
            if e["kind"] == "pipeline" && e["state"] == "ok" {
                break true;
            }
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        finished,
        "pipeline {pipeline} never reached success; saw {seen:#?}"
    );
    assert!(job_ok, "no successful job event; saw {seen:#?}");
    assert!(
        seen.iter()
            .any(|s| s.contains("running") || s.contains("pending")),
        "expected live transitions before success; saw {seen:#?}"
    );
}

/// After a pull, local and `--remote` listings agree (ADR-0017).
#[test]
#[ignore = "needs the e2e GitLab container (GLED_E2E=1)"]
fn list_local_matches_remote() {
    let Some((url, token)) = e2e_env() else {
        return;
    };
    let _serial = serial();
    let tmp = tempfile::tempdir().unwrap();
    let cfg = tmp.path().join("cfg");
    let run = |args: &[&str]| -> (Option<i32>, String) {
        let out = common::gled(&cfg)
            .arg("-C")
            .arg(tmp.path())
            .arg("--no-input")
            .args(args)
            .write_stdin(format!("{token}\n"))
            .output()
            .unwrap();
        (
            out.status.code(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
        )
    };
    let (code, out) = run(&[
        "init",
        "web",
        "--url",
        &url,
        "--token-stdin",
        "--project",
        "gled-e2e/web",
    ]);
    assert_eq!(code, Some(0), "{out}");
    let ids = |extra: &[&str], what: &str| -> Vec<serde_json::Value> {
        let mut args = vec![
            "-C",
            "web",
            "--json",
            "ls",
            what,
            "--all",
            "--columns",
            "id",
        ];
        args.extend_from_slice(extra);
        let (code, out) = run(&args);
        assert_eq!(code, Some(0), "{out}");
        serde_json::from_str::<serde_json::Value>(&out)
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].clone())
            .collect()
    };
    for what in ["jobs", "pipelines"] {
        let local = ids(&[], what);
        let remote = ids(&["--remote", "--remote-max", "100000"], what);
        assert!(!local.is_empty(), "{what}");
        assert_eq!(remote, local, "{what}: local and --remote differ");
    }
    let ok = ids(&["--remote", "--status", "success"], "jobs");
    assert!(!ok.is_empty());
    let (code, out) = run(&[
        "-C", "web", "--json", "ls", "mrs", "--remote", "--state", "all",
    ]);
    assert_eq!(code, Some(0), "{out}");
}
