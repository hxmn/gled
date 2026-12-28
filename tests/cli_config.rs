//! Integration tests for `gled config` (PLAN-0003).

mod harness;

use gled::workspace::{self, Kind};
use predicates::prelude::*;

struct Harness {
    tempdir: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        Self {
            tempdir: tempfile::tempdir().unwrap(),
        }
    }
    fn config_dir(&self) -> std::path::PathBuf {
        self.tempdir.path().join("config")
    }
    fn gled(&self) -> assert_cmd::Command {
        harness::gled(&self.config_dir())
    }
    fn path(&self, relative: &str) -> std::path::PathBuf {
        self.tempdir.path().join(relative)
    }
}

#[test]
fn values_are_set_read_and_unset_in_a_workspace() {
    let env = Harness::new();
    let ws = env.path("proj");
    workspace::create(&ws, Kind::Project).unwrap();
    std::fs::create_dir_all(ws.join("mrs/active")).unwrap();

    env.gled()
        .arg("-C")
        .arg(&ws)
        .args(["config", "set", "fetch.artifacts", "yes"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("fetch.artifacts = true"));

    env.gled()
        .arg("-C")
        .arg(ws.join("mrs/active"))
        .args(["config", "get", "fetch.artifacts"])
        .assert()
        .success()
        .stdout("true\n");

    env.gled()
        .arg("-C")
        .arg(&ws)
        .args(["config", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "fetch.artifacts  true   workspace",
        ));

    env.gled()
        .arg("-C")
        .arg(&ws)
        .args(["config", "unset", "fetch.artifacts"])
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Removed fetch.artifacts"));

    env.gled()
        .arg("-C")
        .arg(&ws)
        .args(["config", "get", "fetch.artifacts"])
        .assert()
        .success()
        .stdout("false\n");
}

#[test]
fn values_are_inherited_and_overridden_by_env() {
    let env = Harness::new();
    let group = env.path("acme");
    let proj = group.join("api");
    workspace::create(&group, Kind::Group).unwrap();
    workspace::create(&proj, Kind::Project).unwrap();

    env.gled()
        .args(["config", "set", "--global", "api.concurrency", "3"])
        .assert()
        .success();
    let global_file = env.config_dir().join("config.toml");
    assert!(
        std::fs::read_to_string(&global_file)
            .unwrap()
            .contains("api.concurrency = 3")
    );

    let get_json = |dir: &std::path::Path| -> serde_json::Value {
        let out = env
            .gled()
            .arg("-C")
            .arg(dir)
            .args(["--json", "config", "get", "api.concurrency"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let v = get_json(&proj);
    assert_eq!(v["value"], "3");
    assert_eq!(v["source"]["kind"], "global");

    env.gled()
        .arg("-C")
        .arg(&group)
        .args(["config", "set", "api.concurrency", "5"])
        .assert()
        .success();
    let v = get_json(&proj);
    assert_eq!(v["value"], "5");
    assert_eq!(v["source"]["kind"], "ancestor");

    let out = env
        .gled()
        .env("GLED_API_CONCURRENCY", "7")
        .arg("-C")
        .arg(&proj)
        .args(["--json", "config", "get", "api.concurrency"])
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["value"], "7");
    assert_eq!(v["source"]["kind"], "env");
    assert_eq!(v["source"]["var"], "GLED_API_CONCURRENCY");

    env.gled()
        .env("GLED_API_CONCURRENCY", "lots")
        .arg("-C")
        .arg(&proj)
        .args(["config", "get", "api.concurrency"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("GLED_API_CONCURRENCY"));
}

#[test]
fn invalid_values_are_rejected() {
    let env = Harness::new();
    let group = env.path("acme");
    workspace::create(&group, Kind::Group).unwrap();

    env.gled()
        .arg("-C")
        .arg(&group)
        .args(["config", "set", "fetch.artifact", "true"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("did you mean \"fetch.artifacts\""));

    env.gled()
        .arg("-C")
        .arg(&group)
        .args(["config", "set", "api.timeout", "soon"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("invalid duration"));

    env.gled()
        .arg("-C")
        .arg(&group)
        .args(["config", "set", "repo.path", "/src/app"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "only be set in a project workspace",
        ));

    env.gled()
        .args(["config", "set", "--global", "repo.path", "/src/app"])
        .assert()
        .code(2);
}

#[test]
fn only_global_values_work_outside_a_workspace() {
    let env = Harness::new();
    let dir = env.path("plain");
    std::fs::create_dir_all(&dir).unwrap();
    env.gled()
        .arg("-C")
        .arg(&dir)
        .args(["config", "set", "fetch.artifacts", "true"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("not inside a gled workspace"));
    env.gled()
        .arg("-C")
        .arg(&dir)
        .args(["config", "get", "fetch.pipelines.since"])
        .assert()
        .success()
        .stdout("90d\n");
    env.gled()
        .arg("-C")
        .arg(&dir)
        .args(["config", "get", "repo.path"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("not set"));
}

#[test]
fn list_all_shows_every_key_as_json() {
    let env = Harness::new();
    let out = env
        .gled()
        .args(["--json", "config", "list", "--all"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let keys: Vec<_> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["key"].as_str().unwrap().to_string())
        .collect();
    assert!(keys.contains(&"fetch.artifacts".to_string()));
    assert!(keys.contains(&"repo.path".to_string()));
}
