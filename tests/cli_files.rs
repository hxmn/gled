//! Materialized files after `gled pull` (plan 0007).

mod common;

use std::path::{Path, PathBuf};

use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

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
        Self { tmp, server }
    }
    fn ws(&self) -> PathBuf {
        self.tmp.path().join("web")
    }
    fn gled(&self) -> assert_cmd::Command {
        let mut c = common::gled(&self.tmp.path().join("cfg"));
        c.arg("-C").arg(self.ws()).arg("--no-input");
        c
    }
    fn pull(&self, extra: &[&str]) -> Value {
        let out = self
            .gled()
            .args(["--json", "pull"])
            .args(extra)
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    }
    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.ws().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
    }
    /// Serve a modified MR list (priority over the fixtures).
    async fn serve_mrs(&self, edit: impl Fn(&mut Vec<Value>)) {
        let mut mrs: Vec<Value> =
            serde_json::from_value(common::fixture("merge_requests.json")).unwrap();
        edit(&mut mrs);
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/merge_requests"))
            .respond_with(ResponseTemplate::new(200).set_body_json(mrs))
            .with_priority(1)
            .mount(&self.server)
            .await;
    }
}

fn tree(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if rel.starts_with(".gled") {
                continue;
            }
            if p.is_dir() {
                walk(root, &p, out);
            } else {
                out.push(rel);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

fn files_detail(report: &Value) -> String {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group"] == "files")
        .unwrap()["detail"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_writes_the_tree_and_files_parse_back() {
    let t = T::new().await;
    t.pull(&[]);
    assert_eq!(
        tree(&t.ws()),
        [
            "issues/closed/2-update-docs.md",
            "issues/open/1-crash-on-start.md",
            "issues/open/3-confidential-report.md",
            "labels.yaml",
            "milestones.yaml",
            "mrs/active/1-add-login-page.md",
            "mrs/active/2-rework-settings.md",
            "mrs/closed/3-abandoned-idea.md",
            "mrs/closed/4-add-notes-file.md",
            "wiki/docs/setup.md",
            "wiki/home.md",
        ]
    );
    let mr1 = t.read("mrs/active/1-add-login-page.md");
    insta::assert_snapshot!("mr_1", mr1);
    insta::assert_snapshot!("issue_1", t.read("issues/open/1-crash-on-start.md"));
    insta::assert_snapshot!("labels_yaml", t.read("labels.yaml"));
    insta::assert_snapshot!("milestones_yaml", t.read("milestones.yaml"));
    assert_eq!(t.read("wiki/home.md"), "# Welcome\n\nProject wiki.\n");

    // The draft prefix is not part of the title; files parse back.
    let mr2 = gled::doc::parse(
        gled::doc::Kind::Mr,
        &t.read("mrs/active/2-rework-settings.md"),
    )
    .unwrap();
    assert!(mr2.draft);
    assert_eq!(mr2.title, "Rework settings");
    let parsed = gled::doc::parse(gled::doc::Kind::Mr, &mr1).unwrap();
    assert_eq!(parsed.iid, Some(1));
    assert_eq!(parsed.labels, ["frontend", "priority::high"]);
    // System notes are hidden by default.
    assert!(!mr1.contains("requested review from"));

    // A second pull with no changes rewrites nothing.
    let report = t.pull(&[]);
    assert!(
        files_detail(&report).starts_with("0 written, 0 moved, 0 removed"),
        "{report:#}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn local_edits_are_merged_and_state_changes_move_files() {
    let t = T::new().await;
    t.pull(&[]);
    let edited_path = "mrs/active/1-add-login-page.md";
    let edited = t.read(edited_path).replace(
        "Implements the login page.",
        "Implements the login page, v2.",
    );
    std::fs::write(t.ws().join(edited_path), &edited).unwrap();

    // Unchanged remote: local edits stay, nothing is reported as conflicting.
    let report = t.pull(&[]);
    assert_eq!(t.read(edited_path), edited);
    assert!(!files_detail(&report).contains("local edits"), "{report:#}");

    // Remote changes to MR 1 (edited locally) and MR 2 (closed remotely).
    t.serve_mrs(|mrs| {
        for m in mrs.iter_mut() {
            if m["iid"] == 1 {
                m["title"] = "Add login page (remote)".into();
                m["updated_at"] = "2026-10-22T10:00:00.000Z".into();
            }
            if m["iid"] == 2 {
                m["state"] = "closed".into();
                m["updated_at"] = "2026-10-22T10:00:00.000Z".into();
            }
        }
    })
    .await;
    let report = t.pull(&[]);
    // The local description edit and the remote title change are merged.
    let merged = t.read(edited_path);
    assert!(
        merged.contains("Implements the login page, v2."),
        "{merged}"
    );
    assert!(
        merged.contains("title: Add login page (remote)"),
        "{merged}"
    );
    assert!(
        files_detail(&report).contains("1 merged with local edits"),
        "{report:#}"
    );
    assert_eq!(
        report["files"]["merged"],
        serde_json::json!(["mrs/active/1-add-login-page.md"])
    );
    // The pre-merge file was backed up.
    assert!(t.ws().join(".gled/backups").is_dir());
    assert!(!t.ws().join("mrs/active/2-rework-settings.md").exists());
    assert!(
        t.read("mrs/closed/2-rework-settings.md")
            .contains("state: closed")
    );
    // The filename stays fixed even though the title changed remotely.
    assert!(!tree(&t.ws()).iter().any(|p| p.contains("remote")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_on_server_removes_unmodified_files() {
    let t = T::new().await;
    t.pull(&[]);
    assert!(t.ws().join("mrs/closed/3-abandoned-idea.md").exists());
    t.serve_mrs(|mrs| mrs.retain(|m| m["iid"] != 3)).await;
    let report = t.pull(&["--full"]);
    assert!(files_detail(&report).contains("1 removed"), "{report:#}");
    assert!(!t.ws().join("mrs/closed/3-abandoned-idea.md").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scaffolds_for_new_items() {
    let t = T::new().await;
    t.pull(&[]);
    t.gled()
        .args(["mr", "new", "Add dark mode", "--source", "feat/dark"])
        .assert()
        .success()
        .stdout(predicates::str::contains("mrs/new/add-dark-mode.md"));
    let d = gled::doc::parse(gled::doc::Kind::Mr, &t.read("mrs/new/add-dark-mode.md")).unwrap();
    assert_eq!(d.iid, None);
    assert_eq!(d.title, "Add dark mode");
    assert_eq!(d.source_branch.as_deref(), Some("feat/dark"));
    assert_eq!(d.target_branch.as_deref(), Some("main"));
    t.gled()
        .args(["mr", "new", "Add dark mode"])
        .assert()
        .code(2)
        .stderr(predicates::str::contains("already exists"));

    t.gled()
        .args(["issue", "new", "Broken link"])
        .assert()
        .success();
    let d = gled::doc::parse(gled::doc::Kind::Issue, &t.read("issues/new/broken-link.md")).unwrap();
    assert_eq!(d.title, "Broken link");

    // Scaffolds are not touched by pull.
    t.pull(&[]);
    assert!(t.ws().join("issues/new/broken-link.md").exists());
}
