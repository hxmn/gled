//! `gled init` and `gled doctor` against a mock GitLab (PLAN-0005).

mod harness;

use gled::store::Store;
use predicates::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn project(id: u64, full: &str, archived: bool) -> Value {
    let name = full.rsplit('/').next().unwrap();
    json!({
        "id": id, "name": name, "path": name, "path_with_namespace": full,
        "default_branch": "main", "web_url": format!("https://gl/{full}"),
        "archived": archived, "visibility": "private",
        "namespace": {"id": 3, "full_path": full.rsplit_once('/').unwrap().0, "kind": "group"}
    })
}

async fn server() -> MockServer {
    harness::mock_gitlab_with(|s| {
        Box::pin(async move {
            Mock::given(method("GET"))
                .and(path("/api/v4/projects/acme%2Fapi"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(project(10, "acme/api", false)),
                )
                .mount(s)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/projects/acme%2Fother"))
                .respond_with(ResponseTemplate::new(200).set_body_json(project(
                    14,
                    "acme/other",
                    false,
                )))
                .mount(s)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/projects"))
                .and(query_param("search", "api"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!([project(10, "acme/api", false)])),
                )
                .mount(s)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/projects"))
                .and(query_param("search", "a"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    project(10, "acme/api", false),
                    project(11, "acme/app", false)
                ])))
                .mount(s)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/groups/acme"))
                .respond_with(ResponseTemplate::new(200).set_body_json(
                    json!({"id": 3, "name": "Acme", "path": "acme", "full_path": "acme"}),
                ))
                .mount(s)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/groups/3/projects"))
                .and(query_param("include_subgroups", "true"))
                .and(query_param("with_shared", "false"))
                .and(query_param("archived", "false"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    project(10, "acme/api", false),
                    project(12, "acme/backend/worker", false),
                    project(13, "acme/backend/legacy-auth", false),
                ])))
                .mount(s)
                .await;
            Mock::given(method("GET"))
                .and(path("/api/v4/projects"))
                .and(query_param("pagination", "keyset"))
                .and(query_param("membership", "true"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                    project(10, "acme/api", false),
                    project(20, "root/dotfiles", false),
                ])))
                .mount(s)
                .await;
        })
    })
    .await
}

struct Harness {
    tempdir: tempfile::TempDir,
}
impl Harness {
    fn new() -> Self {
        Self {
            tempdir: tempfile::tempdir().unwrap(),
        }
    }
    fn gled(&self) -> assert_cmd::Command {
        let mut c = harness::gled(&self.tempdir.path().join("cfg"));
        c.arg("-C").arg(self.tempdir.path()).arg("--no-input");
        c
    }
    fn path(&self, relative: &str) -> std::path::PathBuf {
        self.tempdir.path().join(relative)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_is_initialized_by_path() {
    let s = server().await;
    let t = Harness::new();
    t.gled()
        .args([
            "init",
            "--no-pull",
            "api",
            "--url",
            &s.uri(),
            "--token-stdin",
            "--project",
            "acme/api",
        ])
        .write_stdin("glpat-good\n")
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Initialized project workspace for acme/api",
        ));
    let st = Store::open(&t.path("api/.gled/gled.db")).unwrap();
    assert_eq!(st.meta("kind").unwrap().as_deref(), Some("project"));
    assert_eq!(st.meta("project_id").unwrap().as_deref(), Some("10"));
    assert_eq!(
        st.meta("base_url").unwrap().as_deref(),
        Some(s.uri().as_str())
    );
    assert_eq!(
        st.project_raw().unwrap().unwrap()["path_with_namespace"],
        "acme/api"
    );
    let host = format!("127.0.0.1:{}", s.address().port());
    let cred = st.credentials(&host).unwrap().unwrap();
    assert_eq!(cred.backend, "db");
    assert_eq!(cred.token.as_deref(), Some("glpat-good"));
    assert_eq!(cred.username.as_deref(), Some("root"));

    t.gled()
        .args([
            "init",
            "--no-pull",
            "api",
            "--url",
            &s.uri(),
            "--token-stdin",
            "--project",
            "acme/api",
        ])
        .write_stdin("glpat-good\n")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("already a gled workspace"));

    t.gled()
        .arg("-C")
        .arg(t.path("api"))
        .args(["auth", "status"])
        .assert()
        .success();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn project_is_found_by_search() {
    let s = server().await;
    let t = Harness::new();
    t.gled()
        .args([
            "init",
            "--no-pull",
            "one",
            "--url",
            &s.uri(),
            "--token-env",
            "MY_TOKEN",
            "--search",
            "api",
        ])
        .env("MY_TOKEN", "glpat-good")
        .assert()
        .success();
    assert!(t.path("one/.gled/gled.db").is_file());
    t.gled()
        .args([
            "init",
            "--no-pull",
            "two",
            "--url",
            &s.uri(),
            "--token-env",
            "MY_TOKEN",
            "--search",
            "a",
        ])
        .env("MY_TOKEN", "glpat-good")
        .assert()
        .code(2)
        .stderr(predicate::str::contains("2 projects match"))
        .stderr(predicate::str::contains("acme/app"));
    assert!(!t.path("two/.gled").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_init_is_recursive_and_filtered() {
    let s = server().await;
    let t = Harness::new();
    let out = t
        .gled()
        .args([
            "--json",
            "init",
            "--no-pull",
            "acme",
            "--url",
            &s.uri(),
            "--token-stdin",
            "--group",
            "acme",
            "--exclude",
            "**/legacy-*",
        ])
        .write_stdin("glpat-good\n")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["kind"], "group");
    let created: Vec<_> = v["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["status"].as_str().unwrap(), c["dir"].as_str().unwrap()))
        .collect();
    assert_eq!(created, [("created", "api"), ("created", "backend/worker")]);
    assert_eq!(v["skipped"][0]["path"], "acme/backend/legacy-auth");

    let host = format!("127.0.0.1:{}", s.address().port());
    let child = Store::open(&t.path("acme/backend/worker/.gled/gled.db")).unwrap();
    assert_eq!(
        child.credentials(&host).unwrap().unwrap().backend,
        "inherit"
    );
    assert_eq!(child.credentials(&host).unwrap().unwrap().token, None);
    let root = Store::open(&t.path("acme/.gled/gled.db")).unwrap();
    assert_eq!(root.meta("kind").unwrap().as_deref(), Some("group"));
    assert_eq!(root.index_list().unwrap().len(), 2);

    t.gled()
        .arg("-C")
        .arg(t.path("acme/backend/worker"))
        .args(["auth", "status"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            t.path("acme").display().to_string(),
        ));

    t.gled()
        .arg("-C")
        .arg(t.path("acme"))
        .args(["init", "--no-pull", "other", "--project", "acme/other"])
        .assert()
        .success()
        .stdout(predicate::str::contains("token: inherit"));

    t.gled()
        .arg("-C")
        .arg(t.path("acme/api"))
        .args(["init", "--no-pull", "x", "--project", "acme/other"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("inside the project workspace"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn instance_init_mirrors_full_paths() {
    let s = server().await;
    let t = Harness::new();
    t.gled()
        .args([
            "init",
            "--no-pull",
            "inst",
            "--url",
            &s.uri(),
            "--token-stdin",
            "--instance",
        ])
        .write_stdin("glpat-good\n")
        .assert()
        .success();
    assert!(t.path("inst/acme/api/.gled/gled.db").is_file());
    assert!(t.path("inst/root/dotfiles/.gled/gled.db").is_file());
}

#[test]
fn init_without_inputs_names_the_flags() {
    let t = Harness::new();
    t.gled()
        .args(["init", "--no-pull", "x"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("--url"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn doctor_reports_bad_token() {
    let s = server().await;
    let t = Harness::new();
    let out = t
        .gled()
        .env("GLED_TOKEN", "glpat-bad")
        .args(["--json", "doctor", "--url", &s.uri()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let checks: Value = serde_json::from_slice(&out.stdout).unwrap();
    let status = |name: &str| {
        checks
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .map(|c| c["status"].as_str().unwrap().to_string())
    };
    assert_eq!(status("connection").as_deref(), Some("ok"));
    assert_eq!(status("token").as_deref(), Some("ok"));
    assert_eq!(status("gitlab").as_deref(), Some("fail"));

    t.gled()
        .env("GLED_TOKEN", "glpat-good")
        .args(["doctor", "--url", &s.uri()])
        .assert()
        .success()
        .stdout(predicate::str::contains("read + write"));
}
