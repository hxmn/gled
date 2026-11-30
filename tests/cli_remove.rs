//! `gled remove artifacts|packages` against a mock GitLab (plan 0010).

mod common;

use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct T {
    tmp: tempfile::TempDir,
    server: MockServer,
}

fn job(
    id: i64,
    name: &str,
    git_ref: &str,
    pipeline: i64,
    status: &str,
    finished: &str,
    size: u64,
) -> Value {
    json!({
        "id": id, "name": name, "ref": git_ref, "status": "success",
        "created_at": finished, "finished_at": finished,
        "pipeline": {"id": pipeline, "ref": git_ref, "status": status},
        "artifacts": [{"file_type": "archive", "filename": "artifacts.zip", "size": size}, {"file_type": "trace", "size": 10}],
        "artifacts_file": {"filename": "artifacts.zip", "size": size},
    })
}

impl T {
    async fn new() -> Self {
        let server = MockServer::start().await;
        common::mount_fixtures(&server).await;
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([
                job(
                    103,
                    "build",
                    "main",
                    30,
                    "success",
                    "2026-01-03T00:00:00Z",
                    3000
                ), // latest success on main: kept
                job(
                    102,
                    "build",
                    "main",
                    20,
                    "success",
                    "2026-01-02T00:00:00Z",
                    2000
                ),
                job(
                    101,
                    "build",
                    "feature/x",
                    10,
                    "failed",
                    "2026-01-01T00:00:00Z",
                    1000
                ),
            ])))
            .with_priority(1)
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
        assert!(t.gled().arg("pull").output().unwrap().status.success());
        t
    }
    fn gled(&self) -> assert_cmd::Command {
        let mut c = common::gled(&self.tmp.path().join("cfg"));
        c.arg("-C")
            .arg(self.tmp.path().join("web"))
            .arg("--no-input");
        c
    }
    fn json(&self, args: &[&str]) -> (Option<i32>, Value) {
        let out = self.gled().arg("--json").args(args).output().unwrap();
        (
            out.status.code(),
            serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        )
    }
    async fn deletes(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.method.as_str() == "DELETE")
            .map(|r| r.url.path().to_string())
            .collect()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn artifacts_preview_confirm_delete() {
    let t = T::new().await;
    let (code, v) = t.json(&["remove", "artifacts", "--older-than", "7d", "--dry-run"]);
    assert_eq!(code, Some(0));
    let ids: Vec<i64> = v[0]["artifacts"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["job_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [102, 101]);
    assert_eq!(v[0]["artifacts"]["kept_latest"], 1);
    assert_eq!(
        v[0]["artifacts"]["candidates"][0]["size"], 2000,
        "trace excluded"
    );

    // Human preview.
    t.gled()
        .args(["remove", "artifacts", "--older-than", "7d", "--dry-run"])
        .assert()
        .success()
        .stdout(predicates::str::contains("2 job artifact(s), 2.9 KiB"))
        .stdout(predicates::str::contains("kept: 1 job(s)"));

    // No TTY, no --yes: refused.
    let (code, _) = t.json(&["remove", "artifacts", "--older-than", "7d"]);
    assert_eq!(code, Some(3));
    assert!(t.deletes().await.is_empty());

    // A locked artifact (403) is skipped, not a failure.
    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/1/jobs/101/artifacts"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"message": "403 Forbidden"})))
        .with_priority(1)
        .mount(&t.server)
        .await;
    let (code, v) = t.json(&["remove", "artifacts", "--older-than", "7d", "--yes"]);
    assert_eq!(code, Some(0), "{v:#}");
    let mut d = t.deletes().await;
    d.sort();
    assert_eq!(
        d,
        [
            "/api/v4/projects/1/jobs/101/artifacts",
            "/api/v4/projects/1/jobs/102/artifacts"
        ]
    );
    assert_eq!(v[0]["result"]["deleted"], 1);
    assert_eq!(v[0]["result"]["freed"], 2000);
    assert_eq!(v[0]["result"]["skipped"].as_array().unwrap().len(), 1);

    // Include the latest pipeline per ref; filter by ref.
    let (_, v) = t.json(&[
        "remove",
        "artifacts",
        "--older-than",
        "7d",
        "--dry-run",
        "--no-keep-latest-per-ref",
        "--ref",
        "main",
    ]);
    let ids: Vec<i64> = v[0]["artifacts"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["job_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [103, 102]);

    t.gled()
        .args(["remove", "artifacts", "--older-than", "0s"])
        .assert()
        .code(2);
    t.gled()
        .args(["remove", "artifacts", "--older-than", "soon"])
        .assert()
        .code(2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packages_keep_latest_and_delete() {
    let t = T::new().await;
    let (_, v) = t.json(&["remove", "packages", "--older-than", "1s", "--dry-run"]);
    let c = &v[0]["packages"]["candidates"];
    assert_eq!(c.as_array().unwrap().len(), 1, "{v:#}");
    assert_eq!(c[0]["version"], "1.0.0");
    assert_eq!(c[0]["size"], 20, "size from package files");

    let (code, v) = t.json(&["remove", "packages", "--older-than", "1s", "--yes"]);
    assert_eq!(code, Some(0), "{v:#}");
    assert_eq!(t.deletes().await, ["/api/v4/projects/1/packages/1"]);
    let store = gled::store::Store::open(&t.tmp.path().join("web/.gled/gled.db")).unwrap();
    assert_eq!(store.count("packages").unwrap(), 1);
    let logged: i64 = store
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM oplog WHERE command = 'remove'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(logged, 1);

    let (_, v) = t.json(&[
        "remove",
        "packages",
        "--older-than",
        "1s",
        "--dry-run",
        "--keep-latest",
        "0",
        "--name",
        "nope*",
    ]);
    assert!(
        v[0]["packages"]["candidates"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

// Progress callbacks (plan 0017): the CLI drives its bars from these.

fn selection(ids: &[i64]) -> gled::remove::PackageSelection {
    gled::remove::PackageSelection {
        candidates: ids
            .iter()
            .map(|&id| gled::remove::PackageCandidate {
                package_id: id,
                name: "pkg".into(),
                version: format!("1.0.{id}"),
                package_type: "generic".into(),
                created_at: "2020-01-01T00:00:00Z".into(),
                size: 0,
                git_ref: None,
                status: "default".into(),
            })
            .collect(),
        ..Default::default()
    }
}

fn lib_client(server: &MockServer) -> gled::api::Client {
    gled::api::Client::new(gled::api::ClientOptions::new(
        server.uri(),
        gled::secret::Secret::new("glpat-test"),
    ))
    .unwrap()
}

#[tokio::test]
async fn delete_artifacts_reports_each_finished_item() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let server = MockServer::start().await;
    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/7/jobs/1/artifacts"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/7/jobs/2/artifacts"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({"message": "403 Forbidden"})))
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/7/jobs/3/artifacts"))
        .respond_with(ResponseTemplate::new(204))
        .mount(&server)
        .await;
    let store = gled::store::Store::in_memory().unwrap();
    let c: Vec<_> = (1..=3)
        .map(|id| gled::remove::ArtifactCandidate {
            job_id: id,
            job: "build".into(),
            git_ref: "main".into(),
            pipeline_id: 1,
            finished_at: "2020-01-01T00:00:00Z".into(),
            size: 100,
        })
        .collect();
    let seen = AtomicUsize::new(0);
    let on_item = || {
        seen.fetch_add(1, Ordering::Relaxed);
    };
    let d = gled::remove::delete_artifacts(&lib_client(&server), &store, 7, &c, &on_item).await;
    assert_eq!(d.deleted, 2);
    assert_eq!(d.skipped.len(), 1);
    assert_eq!(
        seen.load(Ordering::Relaxed),
        3,
        "one call per item, skipped included"
    );
}

#[tokio::test]
async fn package_sizes_reports_each_package() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let server = MockServer::start().await;
    for id in [10, 11] {
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/v4/projects/7/packages/{id}/package_files"
            )))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!([{"size": 5}, {"size": id}])),
            )
            .mount(&server)
            .await;
    }
    let mut sel = selection(&[10, 11]);
    let seen = AtomicUsize::new(0);
    let on_item = || {
        seen.fetch_add(1, Ordering::Relaxed);
    };
    let src = gled::remove::package_sizes(
        &lib_client(&server),
        7,
        &mut sel,
        &Default::default(),
        &on_item,
    )
    .await;
    assert_eq!(sel.candidates[0].size, 15);
    assert_eq!(sel.candidates[1].size, 16);
    assert_eq!((src.local, src.fetched), (0, 2));
    assert_eq!(seen.load(Ordering::Relaxed), 2);
}

// Plan 0018: sizes known from the last pull are not fetched again.
#[tokio::test]
async fn package_sizes_uses_known_sizes_without_requests() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/packages/10/package_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .expect(0)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/7/packages/11/package_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"size": 42}])))
        .expect(1)
        .mount(&server)
        .await;
    let mut sel = selection(&[10, 11]);
    let known = std::collections::HashMap::from([(10, 1234)]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let on_item = || {
        calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    };
    let src =
        gled::remove::package_sizes(&lib_client(&server), 7, &mut sel, &known, &on_item).await;
    assert_eq!((sel.candidates[0].size, sel.candidates[1].size), (1234, 42));
    assert_eq!((src.local, src.fetched), (1, 1));
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packages_preview_uses_sizes_from_last_pull() {
    let t = T::new().await;
    let files_requests = || async {
        t.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path().ends_with("/package_files"))
            .count()
    };
    let before = files_requests().await;
    let out = t
        .gled()
        .args(["remove", "packages", "--older-than", "1s", "--dry-run"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("sizes: 1 from the last pull, 0 fetched"),
        "{text}"
    );
    assert_eq!(files_requests().await, before, "no package_files requests");
}

// ADR-0018: `--all` also lists the statuses GitLab hides by default, plus versionless packages;
// `--ref` filters by the building pipeline's ref.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packages_all_lists_hidden_statuses_and_filters_by_ref() {
    use wiremock::matchers::query_param;
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/packages"))
        .and(query_param("status", "hidden"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "id": 9, "name": "tool", "package_type": "generic", "version": "0.9.0",
            "status": "hidden", "created_at": "2026-01-01T00:00:00Z",
            "pipeline": {"id": 77, "ref": "feature/x", "status": "success"}
        }])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/packages/9/package_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"size": 7}])))
        .mount(&t.server)
        .await;
    let package_queries = || async {
        t.server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.method.as_str() == "GET" && r.url.path() == "/api/v4/projects/1/packages")
            .map(|r| r.url.query().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    };

    // Default: one listing, no status filter, hidden package not seen.
    let before = package_queries().await.len();
    let (_, v) = t.json(&["remove", "packages", "--older-than", "1s", "--dry-run"]);
    let ids: Vec<i64> = v[0]["packages"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["package_id"].as_i64().unwrap())
        .collect();
    assert_eq!(ids, [1], "{v:#}");
    let q = package_queries().await;
    assert_eq!(q.len() - before, 1);
    assert!(!q.last().unwrap().contains("status="), "{q:?}");

    // --all: default + hidden + processing + pending_destruction, all with versionless.
    let before = package_queries().await.len();
    let (code, v) = t.json(&[
        "remove",
        "packages",
        "--older-than",
        "1s",
        "--dry-run",
        "--all",
    ]);
    assert_eq!(code, Some(0), "{v:#}");
    let q = package_queries().await[before..].to_vec();
    assert_eq!(q.len(), 4, "{q:?}");
    assert!(
        q.iter().all(|q| q.contains("include_versionless=true")),
        "{q:?}"
    );
    for st in ["hidden", "processing", "pending_destruction"] {
        assert!(
            q.iter().any(|q| q.contains(&format!("status={st}"))),
            "{st}: {q:?}"
        );
    }
    let c = v[0]["packages"]["candidates"].as_array().unwrap();
    let hidden = c
        .iter()
        .find(|c| c["package_id"] == 9)
        .expect("hidden package listed");
    assert_eq!(hidden["status"], "hidden");
    assert_eq!(hidden["ref"], "feature/x");
    assert_eq!(hidden["size"], 7);
    assert_eq!(c.len(), 2, "merged without duplicates: {v:#}");

    // --ref narrows to the feature branch; the preview names the refs.
    let out = t
        .gled()
        .args([
            "remove",
            "packages",
            "--older-than",
            "1s",
            "--dry-run",
            "--all",
        ])
        .args(["--ref", "feature/*"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("by ref: feature/x 1"), "{text}");
    assert!(text.contains("by status: hidden 1"), "{text}");
    assert!(
        text.contains("generic/tool 0.9.0 (2026-01-01, feature/x, 7 B, hidden)"),
        "{text}"
    );
    assert!(text.contains("Total: 1 package version(s)"), "{text}");
}

// ADR-0019: one package's error never aborts sizing. 404 = already gone (dropped from the
// candidates), anything else = size unknown (kept as a candidate).
#[tokio::test]
async fn package_sizes_survives_missing_and_failing_packages() {
    let server = MockServer::start().await;
    let files = |id: i64, r: ResponseTemplate| {
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/v4/projects/7/packages/{id}/package_files"
            )))
            .respond_with(r)
    };
    files(
        1,
        ResponseTemplate::new(200).set_body_json(json!([{"size": 9}])),
    )
    .mount(&server)
    .await;
    files(
        2,
        ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})),
    )
    .mount(&server)
    .await;
    files(
        3,
        ResponseTemplate::new(400).set_body_json(json!({"message": "bad"})),
    )
    .mount(&server)
    .await;
    let mut sel = selection(&[1, 2, 3]);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let on_item = || {
        calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    };
    let src = gled::remove::package_sizes(
        &lib_client(&server),
        7,
        &mut sel,
        &Default::default(),
        &on_item,
    )
    .await;
    let ids: Vec<i64> = sel.candidates.iter().map(|c| c.package_id).collect();
    assert_eq!(ids, [1, 3], "the gone package is no longer a candidate");
    assert_eq!(sel.candidates[0].size, 9);
    assert_eq!(sel.gone.len(), 1);
    assert_eq!(sel.gone[0].package_id, 2);
    assert_eq!(sel.gone[0].version, "1.0.2");
    assert_eq!(sel.size_unknown.len(), 1);
    assert_eq!(sel.size_unknown[0].package_id, 3);
    assert_eq!(src.fetched, 1);
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 3);
}

// Owner's report against 0.18.0: with --all, pending_destruction packages that GitLab purges
// (package_files -> 404) aborted the whole run. Now: pending ones are reported, a vanished
// candidate is "already gone", a 404 on DELETE is "already gone", and the rest is deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packages_all_survives_packages_being_purged() {
    use wiremock::matchers::query_param;
    let t = T::new().await;
    let pkg = |id: i64, version: &str, status: &str| {
        json!({"id": id, "name": "tool", "package_type": "generic", "version": version,
               "status": status, "created_at": "2026-01-01T00:00:00Z"})
    };
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/packages"))
        .and(query_param("status", "pending_destruction"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            // Newer than everything: must not use up the --keep-latest slot.
            json!({"id": 11706, "name": "tool", "package_type": "generic", "version": "9.9.9",
                   "status": "pending_destruction", "created_at": "2026-11-01T00:00:00Z"}),
        ])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/packages"))
        .and(query_param("status", "hidden"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            pkg(11704, "0.1.0", "hidden"), // vanishes: files 404
            pkg(11705, "0.2.0", "hidden"), // files ok, DELETE 404
        ])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    for id in [11706, 11704] {
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/v4/projects/1/packages/{id}/package_files"
            )))
            .respond_with(
                ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})),
            )
            .with_priority(1)
            .mount(&t.server)
            .await;
    }
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/packages/11705/package_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"size": 3}])))
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/api/v4/projects/1/packages/11705"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "404 Not found"})))
        .with_priority(1)
        .mount(&t.server)
        .await;

    let args = ["remove", "packages", "--older-than", "1s", "--all"];
    let out = t.gled().args(args).arg("--dry-run").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        text.contains("already pending deletion on GitLab: 1 version(s)"),
        "{text}"
    );
    assert!(
        text.contains("already gone (404), skipped: 1 version(s)"),
        "{text}"
    );
    assert!(text.contains("11704 tool 0.1.0 (hidden)"), "{text}");
    assert!(text.contains("kept: 1 newest version(s)"), "{text}");
    // 1.1.0 (the newest real version) is kept; 1.0.0 and 0.2.0 are candidates.
    assert!(text.contains("Total: 2 package version(s)"), "{text}");
    assert!(
        !text.contains("generic/tool 1.1.0"),
        "newest real version kept: {text}"
    );

    let (code, v) = t.json(&[args.as_slice(), &["--yes"]].concat());
    assert_eq!(code, Some(0), "{v:#}");
    let r = &v[0]["result"];
    assert_eq!(r["deleted"], 1, "{v:#}");
    assert_eq!(r["gone"][0][0], 11705, "{v:#}");
    assert!(r["failed"].as_array().unwrap().is_empty(), "{v:#}");
    assert_eq!(v[0]["packages"]["already_pending"], 1);
    let deletes = t.deletes().await;
    assert!(
        !deletes
            .iter()
            .any(|d| d.ends_with("/11706") || d.ends_with("/11704")),
        "{deletes:?}"
    );
}

// ADR-0019: a size that cannot be read (not 404) keeps the run going but exits 4.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn packages_unknown_size_is_a_partial_failure() {
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/packages/1/package_files"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"message": "bad"})))
        .with_priority(1)
        .mount(&t.server)
        .await;
    // Local sizes from the last pull would hide the error; forget them.
    let store = gled::store::Store::open(&t.tmp.path().join("web/.gled/gled.db")).unwrap();
    store
        .conn()
        .execute("UPDATE packages SET size = NULL", [])
        .unwrap();
    let out = t
        .gled()
        .args(["remove", "packages", "--older-than", "1s", "--dry-run"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(4), "{text}");
    assert!(
        text.contains("WARNING: size unknown (counted as 0): 1 version(s)"),
        "{text}"
    );
    assert!(text.contains("Total: 1 package version(s)"), "{text}");
}
