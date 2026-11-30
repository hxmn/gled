//! `gled pull` against a mock serving real captured GitLab responses (plan 0006).

mod common;

use gled::store::Store;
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
    fn gled(&self) -> assert_cmd::Command {
        let mut c = common::gled(&self.tmp.path().join("cfg"));
        c.arg("-C")
            .arg(self.tmp.path().join("web"))
            .arg("--no-input");
        c
    }
    fn store(&self) -> Store {
        Store::open(&self.tmp.path().join("web/.gled/gled.db")).unwrap()
    }
    fn pull_json(&self, extra: &[&str]) -> (Option<i32>, Value) {
        let out = self
            .gled()
            .args(["--json", "pull"])
            .args(extra)
            .output()
            .unwrap();
        let v = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code(), v)
    }
    async fn count_requests(&self, p: &str) -> usize {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == p)
            .count()
    }
}

fn len(name: &str) -> i64 {
    common::fixture(name).as_array().unwrap().len() as i64
}

fn notes_in(prefix: &str) -> i64 {
    std::fs::read_dir(common::fixtures_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with(prefix) && n.ends_with("_discussions.json"))
        .map(|n| {
            common::fixture(&n)
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["notes"].as_array().unwrap().len() as i64)
                .sum::<i64>()
        })
        .sum()
}

fn group<'a>(report: &'a Value, name: &str) -> &'a Value {
    report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["group"] == name)
        .unwrap_or_else(|| panic!("no group {name} in {report}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_pull_stores_everything() {
    let t = T::new().await;
    let (code, report) = t.pull_json(&[]);
    assert_eq!(code, Some(0), "{report:#}");
    let s = t.store();
    assert_eq!(
        s.count("merge_requests").unwrap(),
        len("merge_requests.json")
    );
    assert_eq!(s.count("issues").unwrap(), len("issues.json"));
    assert_eq!(
        s.count("notes").unwrap(),
        notes_in("mr_") + notes_in("issue_")
    );
    assert_eq!(s.count("labels").unwrap(), len("labels.json"));
    assert_eq!(s.count("milestones").unwrap(), len("milestones.json"));
    assert_eq!(s.count("wiki_pages").unwrap(), len("wikis.json"));
    assert_eq!(s.count("branches").unwrap(), len("branches.json"));
    assert_eq!(s.count("releases").unwrap(), len("releases.json"));
    assert_eq!(s.count("pipelines").unwrap(), len("pipelines.json"));
    let jobs: i64 = (1..=len("pipelines.json"))
        .map(|i| len(&format!("pipeline_{i}_jobs.json")))
        .sum();
    assert_eq!(s.count("jobs").unwrap(), jobs);
    assert_eq!(s.count("packages").unwrap(), len("packages.json"));
    assert_eq!(s.count("package_files").unwrap(), 2);
    assert_eq!(s.count("environments").unwrap(), len("environments.json"));
    assert!(s.count("users").unwrap() >= 1);
    assert_eq!(s.count("mr_approvals").unwrap(), len("merge_requests.json"));
    assert!(s.count("mr_labels").unwrap() >= 3);

    // Variables: keys and flags only.
    let (n, with_value, raw_has_secret): (i64, i64, bool) = s
        .conn()
        .query_row(
            "SELECT COUNT(*), COUNT(value), MAX(instr(raw, 's3cr3t') > 0) FROM ci_variables",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!((n, with_value, raw_has_secret), (2, 0, false));

    // Draft flag and system notes made it into columns.
    let drafts: i64 = s
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM merge_requests WHERE draft = 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(drafts, 1);
    let system: i64 = s
        .conn()
        .query_row("SELECT COUNT(*) FROM notes WHERE system = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(system > 0);

    assert!(t.tmp.path().join("web/.gled/logs/last-pull.json").is_file());
    assert!(
        group(&report, "mrs")["detail"]
            .as_str()
            .unwrap()
            .contains("4 listed")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn second_pull_is_incremental() {
    let t = T::new().await;
    assert_eq!(t.pull_json(&[]).0, Some(0));
    let wm = t.store().watermark("merge_requests").unwrap().unwrap();
    assert_eq!(
        t.count_requests("/api/v4/projects/1/merge_requests/3/discussions")
            .await,
        1
    );

    let (code, report) = t.pull_json(&[]);
    assert_eq!(code, Some(0), "{report:#}");
    let reqs = t.server.received_requests().await.unwrap();
    let incremental = reqs.iter().any(|r| {
        r.url.path() == "/api/v4/projects/1/merge_requests"
            && r.url.query_pairs().any(|(k, _)| k == "updated_after")
    });
    assert!(incremental, "second pull must send updated_after");
    let events = reqs.iter().any(|r| {
        r.url.path() == "/api/v4/projects/1/events"
            && r.url
                .query_pairs()
                .any(|(k, v)| k == "action" && v == "commented")
    });
    assert!(events, "second pull must read comment events (ADR-0015)");
    // Open MR 1 is refreshed every pull; merged MR 4 has neither changes nor comment events.
    assert_eq!(
        t.count_requests("/api/v4/projects/1/merge_requests/1/discussions")
            .await,
        2
    );
    assert_eq!(
        t.count_requests("/api/v4/projects/1/merge_requests/4/discussions")
            .await,
        1
    );
    assert_eq!(t.store().watermark("merge_requests").unwrap().unwrap(), wm);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_limits_groups() {
    let t = T::new().await;
    let (code, report) = t.pull_json(&["--only", "labels,wiki"]);
    assert_eq!(code, Some(0));
    let names: Vec<_> = report["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["group"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names, ["labels", "wiki", "files"]);
    assert_eq!(t.store().count("merge_requests").unwrap(), 0);
    assert_eq!(
        t.count_requests("/api/v4/projects/1/merge_requests").await,
        0
    );

    t.gled().args(["pull", "--only", "bogus"]).assert().code(2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failing_group_is_partial_and_keeps_watermark() {
    let t = T::new().await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/repository/branches"))
        .respond_with(
            ResponseTemplate::new(500).set_body_json(serde_json::json!({"message": "boom"})),
        )
        .with_priority(1)
        .mount(&t.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v4/projects/1/merge_requests/3/discussions"))
        .respond_with(ResponseTemplate::new(500))
        .with_priority(1)
        .mount(&t.server)
        .await;
    let (code, report) = t.pull_json(&[]);
    assert_eq!(code, Some(4), "{report:#}");
    assert!(
        group(&report, "repo")["error"]
            .as_str()
            .unwrap()
            .contains("boom")
    );
    assert!(
        group(&report, "mrs")["error"]
            .as_str()
            .unwrap()
            .contains("discussion refreshes failed")
    );
    assert!(group(&report, "issues")["error"].is_null());
    // MRs were stored, but the watermark did not advance, so the next pull retries everything.
    let s = t.store();
    assert_eq!(s.count("merge_requests").unwrap(), 4);
    assert_eq!(s.watermark("merge_requests").unwrap(), None);
    assert!(s.watermark("issues").unwrap().is_some());

    t.gled()
        .arg("pull")
        .assert()
        .code(4)
        .stdout(predicates::str::contains("FAILED"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opt_in_variable_values_and_package_downloads() {
    let t = T::new().await;
    for (version, body) in [
        ("1.0.0", "tool-binary-contents"),
        ("1.1.0", "tool-binary-contents-v2"),
    ] {
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/v4/projects/1/packages/generic/tool/{version}/tool.txt"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .with_priority(1)
            .mount(&t.server)
            .await;
    }
    let out = t
        .gled()
        .env("GLED_FETCH_CI_VARIABLE_VALUES", "true")
        .env("GLED_FETCH_PACKAGES", "true")
        .args(["--json", "pull"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let s = t.store();
    let values: i64 = s
        .conn()
        .query_row("SELECT COUNT(value) FROM ci_variables", [], |r| r.get(0))
        .unwrap();
    assert_eq!(values, 2);
    assert_eq!(s.count("blobs").unwrap(), 2);
    let blobs = t.tmp.path().join("web/.gled/blobs/packages");
    let mut found: Vec<String> = walk(&blobs)
        .into_iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    found.sort();
    assert_eq!(found, ["tool-binary-contents", "tool-binary-contents-v2"]);

    // Already downloaded files are not fetched again.
    t.gled()
        .env("GLED_FETCH_PACKAGES", "true")
        .args(["pull", "--only", "packages"])
        .assert()
        .success()
        .stdout(predicates::str::contains("0 downloaded, 2 already present"));
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

// Plan 0020: the event stream that drives the `gled pull` progress line.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pull_reports_progress_events() {
    use std::sync::{Arc, Mutex};

    use gled::sync::{self, Step};

    let server = MockServer::start().await;
    common::mount_fixtures(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    let ws = common::fixture_workspace(&tmp.path().join("web"), &server.uri());
    let client = gled::api::Client::new(gled::api::ClientOptions::new(
        server.uri(),
        gled::secret::Secret::new("glpat-good"),
    ))
    .unwrap();
    let version = gled::api::version::GitlabVersion::parse("18.11.0").unwrap();
    let opts = sync::Options::from_config(
        &gled::config::Config::from_layers(&[]),
        version,
        false,
        None,
    );
    let events: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let rec = events.clone();
    let progress: sync::Progress = Arc::new(move |label: &str, step: Step<'_>| {
        rec.lock()
            .unwrap()
            .push((label.to_string(), format!("{step:?}")));
    });
    let report = sync::pull_project(&client, &ws, &opts, progress).await;
    assert!(!report.failed(), "{report:#?}");

    let events = events.lock().unwrap().clone();
    assert!(
        events.iter().all(|(l, _)| l == "gled-e2e/web"),
        "{events:?}"
    );
    let steps: Vec<&str> = events.iter().map(|(_, s)| s.as_str()).collect();
    // Every group that started also finished, exactly once, and the pull ends with ProjectDone.
    let started: Vec<&str> = steps
        .iter()
        .filter(|s| s.starts_with("Start("))
        .copied()
        .collect();
    let done: Vec<&str> = steps
        .iter()
        .filter(|s| s.starts_with("Done("))
        .copied()
        .collect();
    assert_eq!(started.len(), done.len(), "{steps:?}");
    for s in &started {
        let d = s.replacen("Start(", "Done(", 1);
        assert_eq!(
            done.iter().filter(|x| **x == d).count(),
            1,
            "{d}: {steps:?}"
        );
    }
    for g in ["\"mrs\"", "\"issues\"", "\"ci\"", "\"files\""] {
        assert!(started.iter().any(|s| s.contains(g)), "{g}: {steps:?}");
    }
    assert_eq!(steps.last(), Some(&"ProjectDone"), "{steps:?}");
    // MRs are listed page by page and their discussions counted up to the total.
    assert!(
        steps
            .iter()
            .any(|s| s.starts_with("Listed { group: \"mrs\"")),
        "{steps:?}"
    );
    let last_mr_advance = steps
        .iter()
        .rev()
        .find(|s| s.starts_with("Advance { group: \"mrs\""))
        .expect("mrs advance");
    let nums: Vec<usize> = last_mr_advance
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect();
    assert_eq!(nums.len(), 2, "{last_mr_advance}");
    assert_eq!(
        nums[0], nums[1],
        "advance reaches its total: {last_mr_advance}"
    );
}
