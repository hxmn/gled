//! Integration tests for the meta flags (plan 0002).

use assert_cmd::Command;
use predicates::prelude::*;

fn gled() -> Command {
    let mut cmd = Command::cargo_bin("gled").unwrap();
    cmd.env_remove("GLED_LOG").env("NO_COLOR", "1");
    cmd
}

#[test]
fn version_flag() {
    gled()
        .arg("--version")
        .assert()
        .success()
        .stdout(format!("gled {}\n", env!("CARGO_PKG_VERSION")));
}

#[test]
fn changelog_prints_current_section_only() {
    let heading = format!("## [{}] - ", env!("CARGO_PKG_VERSION"));
    gled()
        .arg("--changelog")
        .assert()
        .success()
        .stdout(predicate::str::starts_with(heading))
        .stdout(predicate::str::contains("## [Unreleased]").not())
        .stdout(predicate::str::contains("]: https://").not());
}

#[test]
fn full_changelog_has_title_and_versions() {
    gled()
        .arg("--full-changelog")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("# Changelog"))
        .stdout(predicate::str::contains("## [0.1.0] - "))
        .stdout(predicate::str::contains("]: https://").not());
}

#[test]
fn changelog_json() {
    let out = gled().args(["--json", "--changelog"]).output().unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["version"], env!("CARGO_PKG_VERSION"));
    assert!(v["changelog"].as_str().unwrap().starts_with("## ["));
}

#[test]
fn meta_flags_are_mutually_exclusive() {
    gled().args(["--changelog", "--agents"]).assert().code(2);
}

#[test]
fn meta_flag_with_command_is_usage_error() {
    gled()
        .args(["--changelog", "completions", "bash"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("cannot be combined"));
}

#[test]
fn no_arguments_prints_help() {
    gled()
        .assert()
        .code(2)
        .stderr(predicate::str::contains("Usage: gled"));
}

#[test]
fn agents_creates_then_is_idempotent_and_preserves_user_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AGENTS.md");

    gled()
        .arg("-C")
        .arg(dir.path())
        .arg("--agents")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Created "));
    let first = std::fs::read_to_string(&path).unwrap();
    assert!(first.starts_with("<!-- gled:agents:start -->"));
    assert!(first.contains(env!("CARGO_PKG_VERSION")));

    gled()
        .arg("-C")
        .arg(dir.path())
        .arg("--agents")
        .assert()
        .success()
        .stdout(predicate::str::starts_with("Already up to date"));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), first);

    // User text around a stale managed section survives an update.
    let custom = "# My project\n\nNotes.\n\n<!-- gled:agents:start -->\nold\n<!-- gled:agents:end -->\n\nFooter\n";
    std::fs::write(&path, custom).unwrap();
    gled()
        .arg("-C")
        .arg(dir.path())
        .args(["--json", "--agents"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"outcome\": \"updated\""));
    let updated = std::fs::read_to_string(&path).unwrap();
    assert!(
        updated.starts_with("# My project\n\nNotes.\n\n<!-- gled:agents:start -->\n# Using gled")
    );
    assert!(updated.ends_with("<!-- gled:agents:end -->\n\nFooter\n"));
    assert!(!updated.contains("\nold\n"));
}

#[test]
fn dash_c_requires_directory() {
    gled()
        .args(["-C", "/definitely/not/here", "--agents"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("not a directory"));
}

#[test]
fn completions_bash() {
    gled()
        .args(["completions", "bash"])
        .assert()
        .success()
        .stdout(predicate::str::contains("_gled"));
}
