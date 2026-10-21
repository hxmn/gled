//! `gled sql` and `gled report` on a workspace pulled from fixtures (plan 0011).

mod common;

use serde_json::Value;
use wiremock::MockServer;

async fn setup() -> (tempfile::TempDir, MockServer) {
    let server = MockServer::start().await;
    common::mount_fixtures(&server).await;
    let tmp = tempfile::tempdir().unwrap();
    // A group root with the fixture project as its only child.
    let root =
        gled::workspace::create(&tmp.path().join("g"), gled::workspace::Kind::Group).unwrap();
    gled::session::Target::from_url(&server.uri())
        .unwrap()
        .save_to(&root)
        .unwrap();
    common::fixture_workspace(&tmp.path().join("g/web"), &server.uri());
    root.store()
        .unwrap()
        .index_upsert(
            &serde_json::json!({"id": 1, "path_with_namespace": "gled-e2e/web"}),
            "web",
        )
        .unwrap();
    let out = common::gled(&tmp.path().join("cfg"))
        .arg("-C")
        .arg(tmp.path().join("g/web"))
        .arg("pull")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    (tmp, server)
}

fn gled(tmp: &tempfile::TempDir, dir: &str) -> assert_cmd::Command {
    let mut c = common::gled(&tmp.path().join("cfg"));
    c.arg("-C").arg(tmp.path().join(dir)).arg("--no-input");
    c
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sql_formats_readonly_and_schema() {
    let (tmp, _s) = setup().await;
    let q = "SELECT iid, state, draft FROM v_merge_requests ORDER BY iid";
    gled(&tmp, "g/web")
        .args(["sql", q])
        .assert()
        .success()
        .stdout(predicates::str::contains("iid  state   draft"))
        .stdout(predicates::str::contains("2    opened  1"));
    gled(&tmp, "g/web")
        .args(["sql", "--format", "csv", q])
        .assert()
        .success()
        .stdout(predicates::str::starts_with(
            "iid,state,draft\n1,opened,0\n",
        ));
    let out = gled(&tmp, "g/web")
        .args(["--json", "sql", q])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v.as_array().unwrap().len(), 4);
    assert_eq!(v[3]["state"], "merged");

    // Read-only.
    gled(&tmp, "g/web")
        .args(["sql", "DELETE FROM merge_requests"])
        .assert()
        .code(1)
        .stderr(predicates::str::contains("readonly"));
    // stdin
    gled(&tmp, "g/web")
        .args(["sql", "-"])
        .write_stdin("SELECT count(*) AS n FROM v_issues")
        .assert()
        .success()
        .stdout(predicates::str::contains("3"));
    gled(&tmp, "g/web")
        .args(["sql", "--schema"])
        .assert()
        .success()
        .stdout(predicates::str::contains("v_mr_flow"))
        .stdout(predicates::str::contains("hours_to_first_review"));

    // From the group root: aggregated with a project column.
    let out = gled(&tmp, "g")
        .args([
            "--json",
            "sql",
            "SELECT count(*) AS n FROM v_merge_requests",
        ])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v, serde_json::json!([{"project": "gled-e2e/web", "n": 4}]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reports_run_on_real_data() {
    let (tmp, _s) = setup().await;
    for r in ["mr-flow", "issues", "ci", "storage"] {
        let out = gled(&tmp, "g/web")
            .args(["--json", "report", r, "--since", "3650d"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{r}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(v.is_object(), "{r}: {v}");
    }
    let out = gled(&tmp, "g/web")
        .args(["--json", "report", "mr-flow", "--since", "3650d"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["weekly"][0]["merged"], 1);
    assert_eq!(v["open"].as_array().unwrap().len(), 2);
    gled(&tmp, "g/web")
        .args(["report", "issues", "--since", "3650d"])
        .assert()
        .success()
        .stdout(predicates::str::contains("== open_age"));
    gled(&tmp, "g/web")
        .args(["report", "ci", "--format", "csv", "--since", "3650d"])
        .assert()
        .success()
        .stdout(predicates::str::contains(
            "# jobs\njob,runs,failed,failure_rate",
        ));
    // Root aggregation.
    let out = gled(&tmp, "g")
        .args(["--json", "report", "storage"])
        .output()
        .unwrap();
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["would_free"][0]["project"], "gled-e2e/web");
    gled(&tmp, "g/web")
        .args(["report", "ci", "--since", "soon"])
        .assert()
        .code(2);
}
