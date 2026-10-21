//! `gled status`, `gled diff`, `gled restore` and merge-on-pull conflicts (plan 0008).

mod common;

use std::path::PathBuf;

use serde_json::Value;
use wiremock::matchers::{method, path, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

const MR1: &str = "mrs/active/1-add-login-page.md";
const ISSUE1: &str = "issues/open/1-crash-on-start.md";

struct T {
    tmp: tempfile::TempDir,
    server: MockServer,
}

impl T {
    async fn new() -> Self {
        let server = MockServer::start().await;
        common::mount_fixtures(&server).await;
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
    fn json(&self, args: &[&str]) -> (Option<i32>, Value) {
        let out = self.gled().arg("--json").args(args).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|_| {
            panic!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            )
        });
        (out.status.code(), v)
    }
    async fn remote_mr1(&self, edit: impl Fn(&mut Value)) {
        let mut mrs: Vec<Value> =
            serde_json::from_value(common::fixture("merge_requests.json")).unwrap();
        for m in mrs.iter_mut().filter(|m| m["iid"] == 1) {
            edit(m);
            m["updated_at"] = "2026-10-22T10:00:00.000Z".into();
        }
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/merge_requests"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mrs))
            .with_priority(1)
            .mount(&self.server)
            .await;
    }
}

fn entries(status: &Value) -> Vec<(String, String)> {
    status[0]["local"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["code"].as_str().unwrap().to_string(),
                e["path"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_lists_local_changes() {
    let t = T::new().await;
    t.gled()
        .args(["status", "--offline"])
        .assert()
        .success()
        .stdout(predicates::str::contains("no local changes"));
    t.gled()
        .args(["status", "--offline", "--exit-code"])
        .assert()
        .code(0);

    t.edit(
        MR1,
        "labels: [frontend, priority::high]",
        "labels: [frontend, bug]",
    );
    t.edit(
        MR1,
        "<!-- gled:reply -->\n\n<!-- gled:thread id=58d0",
        "<!-- gled:reply -->\nWill do.\n\n<!-- gled:thread id=58d0",
    );
    t.edit(
        MR1,
        "<!-- gled:note id=3 author=root -->\nShould this be async?",
        "<!-- gled:note id=3 author=root -->\nShould this be async? (edited)",
    );
    t.edit(ISSUE1, "title: Crash on start", "title: lables: oops");
    std::fs::write(t.ws().join("wiki/home.md"), "# Welcome!\n").unwrap();
    std::fs::remove_file(t.ws().join("wiki/docs/setup.md")).unwrap();
    std::fs::write(t.ws().join("wiki/new-page.md"), "hi\n").unwrap();
    t.gled()
        .args(["issue", "new", "Broken link"])
        .assert()
        .success();

    let (code, status) = t.json(&["status", "--offline", "--exit-code"]);
    assert_eq!(code, Some(5), "an invalid file blocks: {status:#}");
    assert_eq!(
        entries(&status),
        [
            ("A".to_string(), "issues/new/broken-link.md".to_string()),
            ("!".into(), ISSUE1.into()),
            ("M".into(), MR1.into()),
            ("D".into(), "wiki/docs/setup.md".into()),
            ("M".into(), "wiki/home.md".into()),
            ("A".into(), "wiki/new-page.md".into()),
        ]
    );
    let mr = &status[0]["local"][2];
    let summary = mr["summary"].as_str().unwrap();
    assert!(
        summary.contains("labels (+bug -priority::high)"),
        "{summary}"
    );
    assert!(
        summary.contains("1 reply") && summary.contains("1 edited comment"),
        "{summary}"
    );
    assert!(
        status[0]["local"][1]["summary"]
            .as_str()
            .unwrap()
            .contains("line 3")
    );

    // Human output.
    t.gled()
        .args(["status", "--offline"])
        .assert()
        .success()
        .stdout(predicates::str::contains(
            "  M  mrs/active/1-add-login-page.md",
        ));

    // diff shows field changes and patches.
    let (_, diff) = t.json(&["diff", MR1]);
    let types: Vec<&str> = diff[0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["type"].as_str().unwrap())
        .collect();
    assert_eq!(types, ["set", "edit_note", "reply"]);
    t.gled()
        .args(["diff", "wiki/home.md"])
        .assert()
        .success()
        .stdout(predicates::str::contains("+# Welcome!"));

    // restore brings back the synced version.
    t.gled()
        .args(["restore", MR1, "wiki/docs/setup.md"])
        .assert()
        .success();
    let (_, status) = t.json(&["status", "--offline"]);
    let paths: Vec<String> = entries(&status).into_iter().map(|(_, p)| p).collect();
    assert!(!paths.contains(&MR1.to_string()));
    assert!(!paths.contains(&"wiki/docs/setup.md".to_string()));
    t.gled()
        .args(["restore", "issues/new/broken-link.md"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("not tracked"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_overlapping_edits_merge_cleanly() {
    let t = T::new().await;
    t.edit(
        MR1,
        "labels: [frontend, priority::high]",
        "labels: [frontend, priority::high, bug]",
    );
    t.edit(
        MR1,
        "Implements the login page.",
        "Implements the login page (local).",
    );
    t.edit(
        MR1,
        "<!-- gled:new -->",
        "<!-- gled:new -->\nA pending comment",
    );
    t.remote_mr1(|m| {
        m["title"] = "Login page".into();
        m["milestone"] = Value::Null;
    })
    .await;
    let (code, _) = t.json(&["pull", "--only", "mrs"]);
    assert_eq!(code, Some(0));
    let d = gled::doc::parse(gled::doc::Kind::Mr, &t.read(MR1)).unwrap();
    assert_eq!(d.title, "Login page");
    assert_eq!(d.milestone, None);
    assert_eq!(d.labels, ["frontend", "priority::high", "bug"]);
    assert!(
        d.description
            .starts_with("Implements the login page (local).")
    );
    assert_eq!(d.new_comments, ["A pending comment"]);
    assert!(d.conflicts.is_none());
    // Still a local change (relative to the new base), and pulling again keeps it.
    let (_, status) = t.json(&["status", "--offline"]);
    assert_eq!(entries(&status), [("M".to_string(), MR1.to_string())]);
    t.json(&["pull", "--only", "mrs"]);
    assert!(t.read(MR1).contains("A pending comment"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_edits_conflict() {
    let t = T::new().await;
    t.edit(
        MR1,
        "title: Add login page",
        "title: Add login page (local)",
    );
    t.edit(
        MR1,
        "Implements the login page.",
        "Implements the LOCAL login page.",
    );
    t.remote_mr1(|m| {
        m["title"] = "Add login page (remote)".into();
        m["description"] =
            "Implements the REMOTE login page.\n\n- [ ] form\n- [ ] validation".into();
    })
    .await;
    let (_, report) = t.json(&["pull", "--only", "mrs"]);
    assert_eq!(
        report["files"]["conflicted"],
        serde_json::json!([MR1]),
        "{report:#}"
    );
    let text = t.read(MR1);
    assert!(text.contains("conflicts:  # resolve"), "{text}");
    assert!(
        text.contains("title: {local: Add login page (local), remote: Add login page (remote)}"),
        "{text}"
    );
    assert!(text.contains("<<<<<<< local\nImplements the LOCAL login page.\n=======\nImplements the REMOTE login page.\n>>>>>>> remote"), "{text}");
    let (code, status) = t.json(&["status", "--offline", "--exit-code"]);
    assert_eq!(code, Some(5));
    assert_eq!(status[0]["local"][0]["code"], "C");
    assert!(
        status[0]["local"][0]["summary"]
            .as_str()
            .unwrap()
            .contains("title")
    );

    // Resolving: keep local title, take the remote description, drop the block.
    let resolved = gled::doc::parse(gled::doc::Kind::Mr, &text).unwrap();
    let mut d = resolved.clone();
    d.conflicts = None;
    d.description = "Implements the REMOTE login page.\n\n- [ ] form\n- [ ] validation".into();
    std::fs::write(t.ws().join(MR1), gled::doc::render(&d)).unwrap();
    let (code, status) = t.json(&["status", "--offline", "--exit-code"]);
    assert_eq!(code, Some(1), "{status:#}");
    assert_eq!(status[0]["local"][0]["code"], "M");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_files_are_left_alone_by_pull() {
    let t = T::new().await;
    t.edit(MR1, "title: Add login page", "title: [unclosed");
    let before = t.read(MR1);
    t.remote_mr1(|m| m["title"] = "Changed remotely".into())
        .await;
    let (_, report) = t.json(&["pull", "--only", "mrs"]);
    assert_eq!(t.read(MR1), before);
    assert!(
        report["files"]["invalid"][0]
            .as_str()
            .unwrap()
            .starts_with(MR1),
        "{report:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_reports_remote_changes() {
    let t = T::new().await;
    // Remote: MR 1 unchanged (same updated_at as in the DB), MR 2 changed, MR 7 new.
    let mrs: Vec<Value> = serde_json::from_value(common::fixture("merge_requests.json")).unwrap();
    let mut listed: Vec<Value> = mrs
        .iter()
        .filter(|m| m["iid"] == 1 || m["iid"] == 2)
        .cloned()
        .collect();
    listed[1]["updated_at"] = "2030-01-01T00:00:00.000Z".into();
    let mut new = listed[0].clone();
    new["iid"] = 7.into();
    listed.push(new);
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/merge_requests"))
        .and(wiremock::matchers::query_param("per_page", "100"))
        .and(wiremock::matchers::query_param_contains(
            "updated_after",
            "T",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(listed))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/pipelines"))
        .and(query_param_is_missing("source"))
        .and(wiremock::matchers::query_param_contains(
            "updated_after",
            "T",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    let (_, status) = t.json(&["status"]);
    assert_eq!(status[0]["remote"]["merge_requests"], 2, "{status:#}");
    t.gled()
        .arg("status")
        .assert()
        .success()
        .stdout(predicates::str::contains("Remote: 2 merge requests"));
}
