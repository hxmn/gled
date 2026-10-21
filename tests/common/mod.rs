//! Helpers shared by integration tests.
#![allow(dead_code)]

use std::path::Path;

use assert_cmd::Command;

/// A `gled` command isolated from the developer's environment: global config under `config_dir`,
/// no color, no GLED_* overrides.
pub fn gled(config_dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("gled").unwrap();
    for (k, _) in std::env::vars() {
        if k.starts_with("GLED_") || k == "GITLAB_TOKEN" {
            cmd.env_remove(k);
        }
    }
    cmd.env("GLED_CONFIG_DIR", config_dir)
        .env("NO_COLOR", "1")
        .env_remove("XDG_CONFIG_HOME");
    cmd
}
