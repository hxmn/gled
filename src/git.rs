//! Git integration for `repo.path` (shells out to the user's `git`, ADR-0013).

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("cannot run git: {0} (is git installed?)")]
    Spawn(std::io::Error),
    #[error("git {args} failed: {stderr}")]
    Failed { args: String, stderr: String },
    #[error("{0} is not a git repository (check `gled config get repo.path`)")]
    NotARepo(PathBuf),
}

/// A local checkout.
#[derive(Debug, Clone)]
pub struct Repo {
    pub path: PathBuf,
}

impl Repo {
    /// Open `path`, verifying it is a git work tree.
    pub fn open(path: &Path) -> Result<Self, GitError> {
        let repo = Self {
            path: path.to_path_buf(),
        };
        match repo.run(&["rev-parse", "--is-inside-work-tree"]) {
            Ok(out) if out.trim() == "true" => Ok(repo),
            _ => Err(GitError::NotARepo(path.to_path_buf())),
        }
    }

    /// Run git with `args` in the repo; returns stdout.
    pub fn run(&self, args: &[&str]) -> Result<String, GitError> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.path)
            .args(args)
            .output()
            .map_err(GitError::Spawn)?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(GitError::Failed {
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    }

    pub fn current_branch(&self) -> Result<String, GitError> {
        let b = self
            .run(&["rev-parse", "--abbrev-ref", "HEAD"])?
            .trim()
            .to_string();
        if b == "HEAD" {
            return Err(GitError::Failed {
                args: "rev-parse --abbrev-ref HEAD".into(),
                stderr: "detached HEAD; check out a branch first".into(),
            });
        }
        Ok(b)
    }

    pub fn last_subject(&self) -> Result<String, GitError> {
        Ok(self.run(&["log", "-1", "--format=%s"])?.trim().to_string())
    }

    pub fn local_branches(&self) -> Result<Vec<String>, GitError> {
        Ok(self
            .run(&["for-each-ref", "--format=%(refname:short)", "refs/heads"])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    pub fn has_local_branch(&self, name: &str) -> bool {
        self.run(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ])
        .is_ok()
    }

    /// `git push -u origin <branch>`.
    pub fn push_upstream(&self, branch: &str) -> Result<(), GitError> {
        self.run(&["push", "-u", "origin", branch]).map(drop)
    }

    /// Check out an MR's source branch without ever resetting an existing local branch.
    pub fn checkout_branch(&self, branch: &str) -> Result<String, GitError> {
        if self.has_local_branch(branch) {
            self.run(&["checkout", branch])?;
            return Ok(format!("switched to existing local branch {branch}"));
        }
        self.run(&["fetch", "origin", branch])?;
        self.run(&[
            "checkout",
            "-b",
            branch,
            "--track",
            &format!("origin/{branch}"),
        ])?;
        Ok(format!("created {branch} tracking origin/{branch}"))
    }

    /// Fetch `refs/merge-requests/<iid>/head` into `mr/<iid>` and check it out (fork MRs).
    pub fn checkout_mr_ref(&self, iid: i64) -> Result<String, GitError> {
        let local = format!("mr/{iid}");
        if self.has_local_branch(&local) {
            self.run(&["checkout", &local])?;
            return Ok(format!("switched to existing local branch {local}"));
        }
        self.run(&[
            "fetch",
            "origin",
            &format!("refs/merge-requests/{iid}/head:{local}"),
        ])?;
        self.run(&["checkout", &local])?;
        Ok(format!(
            "created {local} from refs/merge-requests/{iid}/head"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let st = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            st.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&st.stderr)
        );
    }

    #[test]
    fn queries_read_the_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        git(d, &["init", "-q", "-b", "main"]);
        git(
            d,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "First subject",
            ],
        );
        git(d, &["branch", "feat/x"]);
        let r = Repo::open(d).unwrap();
        assert_eq!(r.current_branch().unwrap(), "main");
        assert_eq!(r.last_subject().unwrap(), "First subject");
        assert_eq!(r.local_branches().unwrap(), ["feat/x", "main"]);
        assert!(r.has_local_branch("feat/x"));
        assert!(!r.has_local_branch("nope"));
        assert_eq!(
            r.checkout_branch("feat/x").unwrap(),
            "switched to existing local branch feat/x"
        );
        assert!(Repo::open(&d.join("missing")).is_err());
    }
}
