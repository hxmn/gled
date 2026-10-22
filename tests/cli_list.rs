//! `gled list` / `gled ls` against a pulled fixture workspace (plan 0016).

mod common;

use std::path::PathBuf;

use serde_json::Value;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

struct T {
    tmp: tempfile::TempDir,
    server: MockServer,
}

impl T {
    /// A group root `g/` with the fixture project pulled into `g/web`.
    async fn new() -> Self {
        let server = MockServer::start().await;
        // `GET /projects/1/jobs` (for --remote): every job of the captured pipelines.
        // Pipeline 7's build job gets artifacts (the captured jobs have none), for pull and --remote.
        let mut p7 = common::fixture("pipeline_7_jobs.json");
        for j in p7.as_array_mut().unwrap() {
            if j["name"] == "build" {
                j["artifacts"] = serde_json::json!([
                    {"file_type": "archive", "size": 2048, "filename": "artifacts.zip", "file_format": "zip"},
                    {"file_type": "trace", "size": 900, "filename": "job.log", "file_format": null}
                ]);
                j["artifacts_file"] =
                    serde_json::json!({"filename": "artifacts.zip", "size": 2048});
            }
        }
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/pipelines/7/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(p7.clone()))
            .with_priority(1)
            .mount(&server)
            .await;
        let mut jobs = p7.as_array().unwrap().clone();
        for id in (1..=6).rev() {
            jobs.extend(
                common::fixture(&format!("pipeline_{id}_jobs.json"))
                    .as_array()
                    .unwrap()
                    .clone(),
            );
        }
        Mock::given(method("GET"))
            .and(path("/api/v4/projects/1/jobs"))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(jobs)))
            .mount(&server)
            .await;
        common::mount_fixtures(&server).await;
        let tmp = tempfile::tempdir().unwrap();
        let root =
            gled::workspace::create(&tmp.path().join("g"), gled::workspace::Kind::Group).unwrap();
        let target = gled::session::Target::from_url(&server.uri()).unwrap();
        target.save_to(&root).unwrap();
        let store = root.store().unwrap();
        store
            .index_upsert(&common::fixture("project.json"), "web")
            .unwrap();
        store
            .cred_set(&target.host, target.display_url(), "db", Some("glpat-good"))
            .unwrap();
        common::fixture_workspace(&tmp.path().join("g/web"), &server.uri());
        let t = Self { tmp, server };
        let out = t.gled_in("g/web").arg("pull").output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        t
    }
    fn gled_in(&self, dir: &str) -> assert_cmd::Command {
        let mut c = common::gled(&self.tmp.path().join("cfg"));
        c.arg("-C").arg(self.tmp.path().join(dir)).arg("--no-input");
        c
    }
    fn out(&self, dir: &str, args: &[&str]) -> (Option<i32>, String, String) {
        let o = self.gled_in(dir).args(args).output().unwrap();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
    fn json(&self, args: &[&str]) -> Vec<Value> {
        self.json_in("g/web", args)
    }
    fn json_in(&self, dir: &str, args: &[&str]) -> Vec<Value> {
        let mut a = vec!["--json"];
        a.extend_from_slice(args);
        let (code, out, err) = self.out(dir, &a);
        assert_eq!(code, Some(0), "{args:?}: {err}");
        serde_json::from_str::<Value>(&out)
            .unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
            .as_array()
            .unwrap()
            .clone()
    }
    async fn requests_since(&self, n: usize) -> Vec<String> {
        let all = self.server.received_requests().await.unwrap();
        all[n..]
            .iter()
            .map(|r| format!("{} {}", r.method, r.url.path()))
            .collect()
    }
    async fn request_count(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }
}

fn col(rows: &[Value], c: &str) -> Vec<Value> {
    rows.iter().map(|r| r[c].clone()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_resource_lists() {
    let t = T::new().await;
    let (code, out, _) = t.out("g/web", &["ls"]);
    assert_eq!(code, Some(0));
    for r in [
        "mrs",
        "pipelines",
        "jobs",
        "artifacts",
        "packages",
        "branches",
        "labels",
        "wiki",
        "projects",
    ] {
        assert!(out.lines().any(|l| l.starts_with(r)), "{r} missing:\n{out}");
    }
    for r in [
        "mrs",
        "issues",
        "comments",
        "pipelines",
        "jobs",
        "artifacts",
        "packages",
        "deployments",
        "environments",
        "schedules",
        "variables",
        "branches",
        "tags",
        "releases",
        "labels",
        "milestones",
        "members",
        "wiki",
        "projects",
    ] {
        let (code, text, err) = t.out("g/web", &["list", r, "--all"]);
        assert_eq!(code, Some(0), "{r}: {err}");
        assert!(!text.trim().is_empty(), "{r}");
        t.json(&["list", r, "--all"]);
    }
    // Aliases for the command and the resources.
    let a = t.json(&["ls", "mr", "--state", "all"]);
    let b = t.json(&["list", "merge-requests", "--state", "all"]);
    assert_eq!(a, b);
    assert_eq!(a.len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn filters_sorting_and_columns() {
    let t = T::new().await;
    // Defaults: open MRs, newest update first.
    let open = t.json(&["ls", "mrs"]);
    assert!(open.iter().all(|m| m["state"] == "opened") && open.len() == 2);
    let all = t.json(&["ls", "mrs", "--state", "all", "--sort", "iid"]);
    assert_eq!(col(&all, "iid"), [1, 2, 3, 4].map(Value::from));
    let rev = t.json(&[
        "ls",
        "mrs",
        "--state",
        "all",
        "--sort",
        "iid",
        "--reverse",
        "--limit",
        "2",
    ]);
    assert_eq!(col(&rev, "iid"), [4, 3].map(Value::from));
    let merged = t.json(&["ls", "mrs", "--state", "merged"]);
    assert_eq!(col(&merged, "iid"), [Value::from(4)]);

    // Jobs: status, name, ref and --where.
    let jobs = t.json(&["ls", "jobs", "--all"]);
    assert!(!jobs.is_empty());
    let failed = t.json(&["ls", "jobs", "--all", "--status", "failed"]);
    assert!(failed.iter().all(|j| j["status"] == "failed"));
    let mains = t.json(&["ls", "jobs", "--all", "--ref", "main"]);
    assert!(mains.iter().all(|j| j["ref"] == "main"));
    let named = t.json(&["ls", "jobs", "--all", "--name", "BUILD"]);
    assert!(!named.is_empty());
    assert!(
        named
            .iter()
            .all(|j| j["name"].as_str().unwrap().to_lowercase().contains("build"))
    );
    let ids = col(&t.json(&["ls", "jobs", "--all"]), "id");
    let mut sorted = ids.clone();
    sorted.sort_by_key(|v| std::cmp::Reverse(v.as_i64()));
    assert_eq!(ids, sorted, "jobs default to id:desc");
    let wh = t.json(&[
        "ls",
        "jobs",
        "--all",
        "--where",
        "status!=success",
        "--where",
        "stage~*",
    ]);
    assert!(wh.iter().all(|j| j["status"] != "success"));

    // Artifacts: logs excluded, sizes filterable.
    let arts = t.json(&["ls", "artifacts", "--larger-than", "1KiB"]);
    assert_eq!(col(&arts, "filename"), [Value::from("artifacts.zip")]);
    let (_, text, _) = t.out("g/web", &["ls", "artifacts"]);
    assert!(text.contains("2.0 KiB"), "{text}");

    // Packages by size.
    let big = t.json(&[
        "ls",
        "packages",
        "--larger-than",
        "1B",
        "--sort",
        "size:desc",
    ]);
    let sizes: Vec<i64> = big.iter().map(|p| p["size"].as_i64().unwrap()).collect();
    assert!(sizes.windows(2).all(|w| w[0] >= w[1]));

    // --columns limits JSON too; `+col` extends the text defaults.
    let narrow = t.json(&["ls", "pipelines", "--columns", "id,status"]);
    assert_eq!(narrow[0].as_object().unwrap().len(), 2);
    let (_, text, _) = t.out("g/web", &["ls", "pipelines", "--columns", "+web_url"]);
    assert!(text.lines().next().unwrap().ends_with("WEB_URL"), "{text}");
    let (_, csv, _) = t.out(
        "g/web",
        &["ls", "labels", "--format", "csv", "--columns", "name"],
    );
    assert!(csv.starts_with("name\n"), "{csv}");

    // Limit footer on stderr.
    let (_, _, err) = t.out("g/web", &["ls", "jobs", "--limit", "1"]);
    assert!(err.contains("1 of "), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_errors() {
    let t = T::new().await;
    for args in [
        &["ls", "branches", "--label", "x"][..],
        &["ls", "jobs", "--state", "opened"],
        &["ls", "jobs", "--sort", "nope"],
        &["ls", "jobs", "--where", "nope=1"],
        &["ls", "jobs", "--where", "id>abc"],
        &["ls", "jobs", "--columns", "id,nope"],
        &["ls", "jobs", "--since", "soon"],
        &["ls", "bogus"],
        &["ls", "--remote"],
    ] {
        let (code, _, err) = t.out("g/web", args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
    }
    let (_, _, err) = t.out("g/web", &["ls", "branches", "--label", "x"]);
    assert!(
        err.contains("--label does not apply to branches; it works with: mrs, issues"),
        "{err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shortcuts_keep_their_shape() {
    let t = T::new().await;
    let mr = t.json(&["mr", "list"]);
    assert_eq!(mr, t.json(&["ls", "mrs"]));
    for f in [
        "iid",
        "state",
        "draft",
        "title",
        "author",
        "source_branch",
        "target_branch",
        "labels",
        "reviewers",
        "updated_at",
    ] {
        assert!(mr[0].get(f).is_some(), "mr list lost {f}");
    }
    let (_, text, _) = t.out("g/web", &["mr", "list"]);
    assert!(
        text.contains("Draft: Rework settings") && !text.contains("Draft: Draft:"),
        "{text}"
    );
    assert!(text.lines().next().unwrap().starts_with("IID"), "{text}");
    assert_eq!(t.json(&["issue", "list", "--state", "all"]).len(), 3);
    let pl = t.json(&["pipeline", "list", "--ref", "main", "--sort", "id"]);
    assert!(pl.iter().all(|p| p["ref"] == "main"));
    for f in [
        "id",
        "status",
        "ref",
        "sha",
        "source",
        "user",
        "created_at",
        "duration",
        "jobs",
        "failed_jobs",
    ] {
        assert!(pl[0].get(f).is_some(), "pipeline list lost {f}");
    }
    // Shortcuts gained the new flags.
    let n = t.json(&[
        "mr", "list", "--state", "all", "--sort", "iid:desc", "--limit", "1",
    ]);
    assert_eq!(n[0]["iid"], 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_roots_aggregate() {
    let t = T::new().await;
    let rows = t.json_in("g", &["ls", "mrs", "--state", "all"]);
    assert_eq!(rows.len(), 4);
    assert!(rows.iter().all(|r| r["project"] == "gled-e2e/web"));
    let (_, text, _) = t.out("g", &["ls", "jobs", "--limit", "2"]);
    assert!(
        text.lines().next().unwrap().starts_with("PROJECT"),
        "{text}"
    );
    // `mr list` works in roots now too.
    assert_eq!(t.json_in("g", &["mr", "list", "--state", "all"]).len(), 4);
    let projects = t.json_in("g", &["ls", "projects"]);
    assert_eq!(col(&projects, "path"), [Value::from("gled-e2e/web")]);
    assert_eq!(projects[0]["local_dir"], "web");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn remote_matches_local_and_writes_nothing() {
    let t = T::new().await;
    let db = PathBuf::from(t.tmp.path()).join("g/web/.gled/gled.db");
    let before = std::fs::metadata(&db).unwrap().modified().unwrap();
    let n = t.request_count().await;

    let key = |rows: Vec<Value>, cols: &[&str]| -> Vec<Vec<Value>> {
        rows.iter()
            .map(|r| cols.iter().map(|c| r[*c].clone()).collect())
            .collect()
    };
    for (args, cols) in [
        (
            &["ls", "mrs", "--state", "all", "--sort", "iid"][..],
            &["iid", "state", "title", "author", "labels", "reviewers"][..],
        ),
        (
            &["ls", "issues", "--state", "all", "--sort", "iid"],
            &["iid", "state", "title", "labels", "assignees"],
        ),
        (
            &["ls", "pipelines", "--all"],
            &["id", "status", "ref", "sha"],
        ),
        (
            &["ls", "jobs", "--all"],
            &["id", "name", "status", "stage", "artifacts_size"],
        ),
        (
            &["ls", "artifacts", "--all", "--sort", "job_id,filename"],
            &["job_id", "file_type", "filename", "size"],
        ),
        (
            &["ls", "packages", "--all"],
            &["id", "name", "version", "size", "files"],
        ),
        (
            &["ls", "branches", "--all"],
            &["name", "commit_sha", "protected", "is_default"],
        ),
        (&["ls", "labels", "--all"], &["name", "color"]),
        (&["ls", "members", "--all"], &["username", "role"]),
        (&["ls", "wiki", "--all"], &["slug", "size"]),
    ] {
        let local = t.json(args);
        let mut r = args.to_vec();
        r.push("--remote");
        let remote = t.json(&r);
        assert!(!local.is_empty(), "{args:?}");
        assert_eq!(key(remote, cols), key(local, cols), "{args:?}");
    }
    // Remote in a root: per child project, with the project column.
    let rows = t.json_in("g", &["ls", "pipelines", "--remote", "--limit", "1"]);
    assert_eq!(rows[0]["project"], "gled-e2e/web");

    let reqs = t.requests_since(n).await;
    assert!(reqs.iter().all(|r| r.starts_with("GET ")), "{reqs:?}");
    assert!(
        reqs.iter().any(|r| r == "GET /api/v4/projects/1/jobs"),
        "{reqs:?}"
    );
    assert_eq!(
        std::fs::metadata(&db).unwrap().modified().unwrap(),
        before,
        "--remote must not write the DB"
    );

    // The cap warns.
    let (code, _, err) = t.out("g/web", &["ls", "jobs", "--remote", "--remote-max", "1"]);
    assert_eq!(code, Some(0));
    assert!(err.contains("only the newest 1 jobs were fetched"), "{err}");
    let (code, _, err) = t.out("g/web", &["ls", "comments", "--remote"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("only listed from the local database"), "{err}");
}
