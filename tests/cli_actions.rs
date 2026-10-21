//! glab-like commands against a mock GitLab (plan 0012).

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use predicates::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

struct T {
    tmp: tempfile::TempDir,
    server: MockServer,
}

impl T {
    async fn new() -> Self {
        let server = MockServer::start().await;
        common::mount_fixtures(&server).await;
        for (list, kind) in [
            ("merge_requests.json", "merge_requests"),
            ("issues.json", "issues"),
        ] {
            for item in common::fixture(list).as_array().unwrap() {
                Mock::given(method("GET"))
                    .and(path(format!("/api/v4/projects/1/{kind}/{}", item["iid"])))
                    .respond_with(ResponseTemplate::new(200).set_body_json(item.clone()))
                    .with_priority(3)
                    .mount(&server)
                    .await;
            }
        }
        for m in ["PUT", "POST"] {
            Mock::given(method(m))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"id": 77, "state": "closed"})),
                )
                .with_priority(9)
                .mount(&server)
                .await;
        }
        let tmp = tempfile::tempdir().unwrap();
        common::fixture_workspace(&tmp.path().join("web"), &server.uri());
        let t = Self { tmp, server };
        assert!(t.gled().arg("pull").output().unwrap().status.success());
        t
    }
    fn ws(&self) -> PathBuf {
        self.tmp.path().join("web")
    }
    fn gled(&self) -> assert_cmd::Command {
        let mut c = common::gled(&self.tmp.path().join("cfg"));
        c.arg("-C").arg(self.ws()).arg("--no-input");
        c
    }
    fn json(&self, args: &[&str]) -> (Option<i32>, Value) {
        let out = self.gled().arg("--json").args(args).output().unwrap();
        (
            out.status.code(),
            serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        )
    }
    async fn writes(&self) -> Vec<Request> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.method.as_str() != "GET")
            .collect()
    }
}

fn body(r: &Request) -> Value {
    serde_json::from_slice(&r.body).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_and_view_are_local() {
    let t = T::new().await;
    let (_, v) = t.json(&["mr", "list"]);
    let iids: Vec<i64> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["iid"].as_i64().unwrap())
        .collect();
    assert_eq!(iids.len(), 2, "open MRs only: {v}");
    let (_, v) = t.json(&["mr", "list", "--state", "all", "--label", "backend"]);
    assert_eq!(v.as_array().unwrap().len(), 2);
    let (_, v) = t.json(&["mr", "list", "--state", "merged"]);
    assert_eq!(v[0]["iid"], 4);
    t.gled()
        .args(["mr", "list"])
        .assert()
        .success()
        .stdout(predicates::str::contains("Draft: Rework settings"))
        .stdout(predicates::str::contains("Draft: Draft:").not());
    t.gled()
        .args(["mr", "view", "1"])
        .assert()
        .success()
        .stdout(predicates::str::contains("!1 Add login page  [opened]"))
        .stdout(predicates::str::contains("3 thread(s) (1 unresolved)"));
    let (_, v) = t.json(&["issue", "list", "--state", "all"]);
    assert_eq!(v.as_array().unwrap().len(), 3);
    t.gled()
        .args(["issue", "view", "1"])
        .assert()
        .success()
        .stdout(predicates::str::contains("#1 Crash on start"));
    let (_, v) = t.json(&["pipeline", "list", "--ref", "main"]);
    assert!(v.as_array().unwrap().iter().all(|p| p["ref"] == "main"));
    t.gled()
        .args(["pipeline", "view", "6"])
        .assert()
        .success()
        .stdout(predicates::str::contains("== jobs"));
    t.gled().args(["mr", "view", "99"]).assert().code(1);
    // No requests besides the initial pull.
    assert!(t.writes().await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actions_confirm_and_send_the_right_requests() {
    let t = T::new().await;
    // Without --yes and without a TTY: refused.
    t.gled().args(["mr", "approve", "1"]).assert().code(3);
    t.gled().args(["mr", "merge", "1"]).assert().code(3);
    assert!(t.writes().await.is_empty());

    t.gled()
        .args(["mr", "approve", "1", "--yes"])
        .assert()
        .success();
    t.gled()
        .args(["mr", "merge", "1", "--yes", "--squash"])
        .assert()
        .success();
    t.gled()
        .args(["mr", "comment", "1", "-m", "Looks good", "--yes"])
        .assert()
        .success();
    t.gled()
        .args(["issue", "close", "1", "--yes"])
        .assert()
        .success()
        .stdout(predicates::str::contains("#1: closed"));
    t.gled()
        .args(["ci", "run", "--var", "A=1", "--var", "B=x=y", "--yes"])
        .assert()
        .success();
    t.gled()
        .args(["ci", "retry", "6", "--yes"])
        .assert()
        .success();
    t.gled()
        .args(["ci", "cancel", "5", "--job", "--yes"])
        .assert()
        .success();
    t.gled()
        .args(["ci", "run", "--var", "nokey", "--yes"])
        .assert()
        .code(2);

    let w = t.writes().await;
    let seq: Vec<String> = w
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert_eq!(
        seq,
        [
            "POST /api/v4/projects/1/merge_requests/1/approve",
            "PUT /api/v4/projects/1/merge_requests/1/merge",
            "POST /api/v4/projects/1/merge_requests/1/notes",
            "PUT /api/v4/projects/1/issues/1",
            "POST /api/v4/projects/1/pipeline",
            "POST /api/v4/projects/1/pipelines/6/retry",
            "POST /api/v4/projects/1/jobs/5/cancel",
        ]
    );
    let sha = "7ab26938fe459bc7773d253b754897ea53d2d480";
    assert_eq!(body(&w[0])["sha"], sha);
    assert_eq!(body(&w[1])["sha"], sha);
    assert_eq!(body(&w[1])["squash"], true);
    assert_eq!(body(&w[2])["body"], "Looks good");
    assert_eq!(body(&w[3])["state_event"], "close");
    assert_eq!(body(&w[4])["ref"], "main");
    assert_eq!(
        body(&w[4])["variables"],
        json!([{"key": "A", "value": "1", "variable_type": "env_var"}, {"key": "B", "value": "x=y", "variable_type": "env_var"}])
    );
    let store = gled::store::Store::open(&t.ws().join(".gled/gled.db")).unwrap();
    assert_eq!(store.count("oplog").unwrap(), 7);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_log_follows_until_finished() {
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/42/trace"))
        .respond_with(ResponseTemplate::new(200).set_body_string("step 1\n"))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/42/trace"))
        .respond_with(ResponseTemplate::new(200).set_body_string("step 1\nstep 2\ndone\n"))
        .with_priority(2)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/42"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": 42, "status": "running"})),
        )
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/42"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": 42, "status": "success"})),
        )
        .with_priority(2)
        .mount(&t.server)
        .await;
    t.gled()
        .args(["job", "log", "42", "--follow", "--interval", "1"])
        .assert()
        .success()
        .stdout("step 1\nstep 2\ndone\n")
        .stderr(predicates::str::contains("job 42: success"));
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn git_checkout_and_create() {
    let t = T::new().await;
    let remote = t.tmp.path().join("remote.git");
    let clone = t.tmp.path().join("clone");
    git(
        t.tmp.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    git(
        t.tmp.path(),
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "init"]);
    git(&clone, &["push", "-q", "origin", "main"]);
    git(&clone, &["checkout", "-q", "-b", "feature/login"]);
    git(&clone, &["commit", "-q", "--allow-empty", "-m", "login"]);
    git(&clone, &["push", "-q", "origin", "feature/login"]);
    git(&clone, &["checkout", "-q", "main"]);
    git(&clone, &["branch", "-q", "-D", "feature/login"]);

    t.gled()
        .args(["config", "set", "repo.path"])
        .arg(&clone)
        .assert()
        .success();
    t.gled()
        .args(["mr", "checkout", "1"])
        .assert()
        .success()
        .stdout(predicates::str::contains(
            "created feature/login tracking origin/feature/login",
        ));
    // Already present locally: just switch, never reset.
    git(&clone, &["checkout", "-q", "main"]);
    t.gled()
        .args(["mr", "checkout", "1"])
        .assert()
        .success()
        .stdout(predicates::str::contains("existing local branch"));
    let (_, v) = t.json(&["mr", "list"]);
    let mr1 = v
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["iid"] == 1)
        .unwrap();
    assert_eq!(mr1["local"], "yes", "{v}");

    // mr create from a new local branch.
    git(&clone, &["checkout", "-q", "-b", "feat/new"]);
    git(
        &clone,
        &["commit", "-q", "--allow-empty", "-m", "Add the new thing"],
    );
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/repository/branches/feat%2Fnew"))
        .respond_with(
            ResponseTemplate::new(404).set_body_json(json!({"message": "404 Branch Not Found"})),
        )
        .with_priority(1)
        .mount(&t.server)
        .await;
    t.gled()
        .args(["mr", "create", "--yes"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("--push"));
    let created = json!({"id": 900, "iid": 9, "title": "Add the new thing", "state": "opened", "source_branch": "feat/new",
        "target_branch": "main", "updated_at": "2026-10-22T00:00:00Z", "web_url": "https://gitlab.example.com/x/-/merge_requests/9"});
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/1/merge_requests"))
        .respond_with(ResponseTemplate::new(201).set_body_json(created.clone()))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/merge_requests/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(created))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/merge_requests/9/discussions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    t.gled()
        .args(["mr", "create", "--push", "--draft", "--yes"])
        .assert()
        .success()
        .stdout(predicates::str::contains("Created !9"));
    let post = t
        .writes()
        .await
        .into_iter()
        .find(|r| r.url.path() == "/api/v4/projects/1/merge_requests")
        .unwrap();
    assert_eq!(body(&post)["source_branch"], "feat/new");
    assert_eq!(body(&post)["target_branch"], "main");
    assert_eq!(body(&post)["title"], "Draft: Add the new thing");
    // The branch was pushed to the remote.
    let out = Command::new("git")
        .arg("-C")
        .arg(&remote)
        .args(["branch", "--list", "feat/new"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("feat/new"));
    assert!(t.ws().join("mrs/active/9-add-the-new-thing.md").is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn job_log_follow_times_out() {
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/43/trace"))
        .respond_with(ResponseTemplate::new(200).set_body_string(""))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/jobs/43"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"id": 43, "status": "pending"})),
        )
        .with_priority(1)
        .mount(&t.server)
        .await;
    t.gled()
        .args([
            "job",
            "log",
            "43",
            "--follow",
            "--timeout",
            "1s",
            "--interval",
            "1",
        ])
        .assert()
        .code(1)
        .stderr(predicates::str::contains("still pending"));
}
