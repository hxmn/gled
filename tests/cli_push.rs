//! `gled push` against a mock GitLab: exact requests, confirmations, staleness, partial failures
//! (plan 0009).

mod common;

use std::path::PathBuf;

use serde_json::{Value, json};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const MR1: &str = "mrs/active/1-add-login-page.md";
const THREAD: &str = "05a0aa49b339508621d0d36016558c1d666fe2e7";

struct T {
    tmp: tempfile::TempDir,
    server: MockServer,
}

impl T {
    async fn new() -> Self {
        let server = MockServer::start().await;
        common::mount_fixtures(&server).await;
        // Single-item reads (freshness checks and refreshes) from the list fixtures.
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
        // Write endpoints succeed by default.
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id": 1})))
            .with_priority(9)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(json!({"id": 999})))
            .with_priority(9)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .respond_with(ResponseTemplate::new(204))
            .with_priority(9)
            .mount(&server)
            .await;
        let tmp = tempfile::tempdir().unwrap();
        common::fixture_workspace(&tmp.path().join("web"), &server.uri());
        let t = Self { tmp, server };
        let out = t.gled().arg("pull").output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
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
    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws().join(rel)).unwrap()
    }
    fn edit(&self, rel: &str, from: &str, to: &str) {
        let text = self.read(rel);
        assert!(text.contains(from), "{rel} does not contain {from:?}");
        std::fs::write(self.ws().join(rel), text.replacen(from, to, 1)).unwrap();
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
    fn push(&self, args: &[&str]) -> (Option<i32>, Value) {
        let out = self
            .gled()
            .args(["--json", "push"])
            .args(args)
            .output()
            .unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code(), v)
    }
}

fn body(r: &Request) -> Value {
    serde_json::from_slice(&r.body).unwrap_or(Value::Null)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pushes_exact_requests_in_order() {
    let t = T::new().await;
    t.edit(MR1, "title: Add login page", "title: Login page");
    t.edit(MR1, "draft: false", "draft: true");
    t.edit(
        MR1,
        "labels: [frontend, priority::high]",
        "labels: [frontend, bug]",
    );
    t.edit(MR1, "milestone: v1.0", "milestone: null");
    t.edit(
        MR1,
        "Implements the login page.",
        "Implements the login page. Edited.",
    );
    t.edit(MR1, "### [ ] root", "### [x] root");
    t.edit(
        MR1,
        "<!-- gled:note id=3 author=root -->\nShould this be async?",
        "<!-- gled:note id=3 author=root -->\nShould this be async? Yes.",
    );
    t.edit(
        MR1,
        "<!-- gled:reply -->\n",
        "<!-- gled:reply -->\nReplying here.\n",
    );
    t.edit(
        MR1,
        "<!-- gled:new -->",
        "<!-- gled:new -->\nA new comment.",
    );

    // Without --yes and without a TTY: refused, nothing written.
    let (code, plan) = t.push(&[]);
    assert_eq!(code, Some(3));
    assert_eq!(plan[0]["plan"][0]["path"], MR1);
    assert!(t.writes().await.is_empty());
    // Dry run: plan only.
    let (code, _) = t.push(&["--dry-run"]);
    assert_eq!(code, Some(0));
    assert!(t.writes().await.is_empty());

    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(0), "{report:#}");
    let w = t.writes().await;
    let seq: Vec<String> = w
        .iter()
        .map(|r| format!("{} {}", r.method, r.url.path()))
        .collect();
    assert_eq!(
        seq,
        [
            "PUT /api/v4/projects/1/merge_requests/1".to_string(),
            format!("PUT /api/v4/projects/1/merge_requests/1/discussions/{THREAD}/notes/3"),
            format!("POST /api/v4/projects/1/merge_requests/1/discussions/{THREAD}/notes"),
            "POST /api/v4/projects/1/merge_requests/1/notes".to_string(),
            format!("PUT /api/v4/projects/1/merge_requests/1/discussions/{THREAD}"),
        ]
    );
    let update = body(&w[0]);
    assert_eq!(update["title"], "Draft: Login page");
    assert_eq!(update["add_labels"], "bug");
    assert_eq!(update["remove_labels"], "priority::high");
    assert_eq!(update["milestone_id"], 0);
    assert_eq!(
        update["description"],
        "Implements the login page. Edited.\n\n- [ ] form\n- [ ] validation"
    );
    assert!(update.get("state_event").is_none());
    assert_eq!(body(&w[1])["body"], "Should this be async? Yes.");
    assert_eq!(body(&w[2])["body"], "Replying here.");
    assert_eq!(body(&w[3])["body"], "A new comment.");
    assert!(w[4].url.query().unwrap().contains("resolved=true"));

    // The file was rebuilt from the server (the mock did not apply the edits), so nothing is
    // left to push and a second push does not duplicate the comment.
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(0), "{report:#}");
    assert_eq!(t.writes().await.len(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn merges_and_deletions_need_explicit_flags() {
    let t = T::new().await;
    t.edit(MR1, "state: opened", "state: merged");
    std::fs::remove_file(t.ws().join("wiki/home.md")).unwrap();
    let (code, _) = t.push(&["--yes"]);
    assert_eq!(code, Some(3));
    let (code, _) = t.push(&["--yes", "--allow-merge"]);
    assert_eq!(code, Some(3));
    assert!(t.writes().await.is_empty());
    let (code, report) = t.push(&["--yes", "--allow-merge", "--allow-delete"]);
    assert_eq!(code, Some(0), "{report:#}");
    let w = t.writes().await;
    let merge = w
        .iter()
        .find(|r| r.url.path() == "/api/v4/projects/1/merge_requests/1/merge")
        .unwrap();
    assert_eq!(
        body(merge)["sha"],
        "7ab26938fe459bc7773d253b754897ea53d2d480"
    );
    assert!(
        w.iter()
            .any(|r| r.method.as_str() == "DELETE"
                && r.url.path() == "/api/v4/projects/1/wikis/home")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_items_are_skipped() {
    let t = T::new().await;
    t.edit(MR1, "title: Add login page", "title: Local title");
    let mut mr: Value = common::fixture("merge_requests.json")
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["iid"] == 1)
        .unwrap()
        .clone();
    mr["updated_at"] = json!("2030-01-01T00:00:00.000Z");
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/merge_requests/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(mr))
        .with_priority(1)
        .mount(&t.server)
        .await;
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(4), "{report:#}");
    assert_eq!(report[0]["result"]["files"][0]["status"], "skipped");
    assert!(
        report[0]["result"]["files"][0]["message"]
            .as_str()
            .unwrap()
            .contains("gled pull")
    );
    assert!(t.writes().await.is_empty());
    assert!(
        t.read(MR1).contains("title: Local title"),
        "local edits must survive a skip"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partial_failure_keeps_only_what_failed() {
    let t = T::new().await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/1/merge_requests/1/notes"))
        .respond_with(
            ResponseTemplate::new(422).set_body_json(json!({"message": {"note": ["is too long"]}})),
        )
        .with_priority(1)
        .up_to_n_times(1)
        .mount(&t.server)
        .await;
    t.edit(
        MR1,
        "<!-- gled:reply -->\n",
        "<!-- gled:reply -->\nA reply.\n",
    );
    t.edit(
        MR1,
        "<!-- gled:new -->",
        "<!-- gled:new -->\nA comment that fails once.",
    );
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(4), "{report:#}");
    let f = &report[0]["result"]["files"][0];
    assert_eq!(f["status"], "partial");
    let text = t.read(MR1);
    assert!(
        text.contains("A comment that fails once."),
        "the failed comment stays: {text}"
    );
    assert!(
        !text.contains("A reply."),
        "the posted reply is not kept for re-push"
    );
    // Re-run: only the comment is sent again.
    let (code, _) = t.push(&["--yes"]);
    assert_eq!(code, Some(0));
    let posts: Vec<String> = t
        .writes()
        .await
        .iter()
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(
        posts,
        [
            format!("/api/v4/projects/1/merge_requests/1/discussions/{THREAD}/notes"),
            "/api/v4/projects/1/merge_requests/1/notes".to_string(),
            "/api/v4/projects/1/merge_requests/1/notes".to_string(),
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn creates_new_issue_and_moves_the_file() {
    let t = T::new().await;
    let created = json!({
        "id": 500, "iid": 9, "title": "Broken link", "state": "opened", "description": "Describe the problem or the task.",
        "labels": ["bug"], "assignees": [], "author": {"id": 1, "username": "root"},
        "created_at": "2026-10-22T00:00:00.000Z", "updated_at": "2026-10-22T00:00:00.000Z",
        "web_url": "https://gitlab.example.com/gled-e2e/web/-/issues/9"
    });
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/1/issues"))
        .respond_with(ResponseTemplate::new(201).set_body_json(created.clone()))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/issues/9"))
        .respond_with(ResponseTemplate::new(200).set_body_json(created))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path_regex("^/api/v4/projects/1/issues/9/discussions$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    t.gled()
        .args(["issue", "new", "Broken link"])
        .assert()
        .success();
    t.edit("issues/new/broken-link.md", "labels: []", "labels: [bug]");
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(0), "{report:#}");
    let w = t.writes().await;
    assert_eq!(w.len(), 1);
    assert_eq!(body(&w[0])["title"], "Broken link");
    assert_eq!(body(&w[0])["labels"], "bug");
    assert!(!t.ws().join("issues/new/broken-link.md").exists());
    assert!(t.read("issues/open/9-broken-link.md").contains("iid: 9"));
    assert_eq!(
        report[0]["result"]["files"][0]["new_path"],
        "issues/open/9-broken-link.md"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wiki_and_labels() {
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/wikis/home"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"slug": "home", "title": "home", "format": "markdown", "content": "# Welcome\n\nProject wiki."})))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v4/projects/1/wikis"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"slug": "new-page", "title": "new-page", "format": "markdown", "content": "Hello\n"})))
        .with_priority(1)
        .mount(&t.server)
        .await;
    std::fs::write(t.ws().join("wiki/home.md"), "# Welcome\n\nEdited.\n").unwrap();
    std::fs::write(t.ws().join("wiki/new-page.md"), "Hello\n").unwrap();
    let labels = t.read("labels.yaml");
    std::fs::write(
        t.ws().join("labels.yaml"),
        labels.replace("color: \"#FF0000\"", "color: \"#00FF00\"")
            + "- name: shiny\n  color: \"#123456\"\n  description: null\n  priority: null\n",
    )
    .unwrap();
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(0), "{report:#}");
    let w = t.writes().await;
    let find = |m: &str, p: &str| {
        w.iter()
            .find(|r| r.method.as_str() == m && r.url.path() == p)
            .map(body)
    };
    assert_eq!(
        find("PUT", "/api/v4/projects/1/wikis/home").unwrap()["content"],
        "# Welcome\n\nEdited.\n"
    );
    let create = find("POST", "/api/v4/projects/1/wikis").unwrap();
    assert_eq!(create["title"], "new-page");
    assert_eq!(create["format"], "markdown");
    assert_eq!(
        find("PUT", "/api/v4/projects/1/labels/4").unwrap(),
        json!({"color": "#00FF00"})
    );
    assert_eq!(
        find("POST", "/api/v4/projects/1/labels").unwrap()["name"],
        "shiny"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_plans_write_nothing() {
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/users"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    t.edit(MR1, "assignees: [root]", "assignees: [nobody]");
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(5), "{report:#}");
    assert!(
        report[0]["plan"][0]["blocked"]
            .as_str()
            .unwrap()
            .contains("unknown user @nobody")
    );
    t.edit(MR1, "assignees: [nobody]", "assignees: [root, root2]");
    let (code, report) = t.push(&["--yes"]);
    assert_eq!(code, Some(5));
    assert!(
        report[0]["plan"][0]["blocked"]
            .as_str()
            .unwrap()
            .contains("unknown user @root2")
            || report[0]["plan"][0]["blocked"]
                .as_str()
                .unwrap()
                .contains("one assignee")
    );
    t.edit(MR1, "assignees: [root, root2]", "assignees: [root]");
    t.edit(
        MR1,
        "Implements the login page.",
        "Implements the login page.\n/merge",
    );
    let (_, report) = t.push(&["--dry-run"]);
    assert!(
        report[0]["plan"][0]["warnings"][0]
            .as_str()
            .unwrap()
            .contains("quick action"),
        "{report:#}"
    );
    assert!(t.writes().await.is_empty());
}
