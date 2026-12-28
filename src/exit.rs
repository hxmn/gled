//! Process exit codes (PLAN-0001 §3.3) and an error type that carries one.

use std::fmt;

/// Exit codes used by every gled command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Ok = 0,
    Error = 1,
    /// Usage error. Also used by clap itself.
    Usage = 2,
    /// A server-changing command needs confirmation, but there is no TTY and no `--yes`.
    ConfirmationRequired = 3,
    /// Some documents or projects failed; the rest succeeded.
    Partial = 4,
    /// Blocked by conflicts or invalid files.
    Blocked = 5,
}

impl Exit {
    pub fn code(self) -> u8 {
        self as u8
    }
}

impl From<Exit> for std::process::ExitCode {
    fn from(error: Exit) -> Self {
        std::process::ExitCode::from(error.code())
    }
}

/// An error that maps to a specific exit code. Library code returns its own error types; command
/// handlers wrap them (or create this directly) when the exit code matters.
#[derive(Debug)]
pub struct ExitError {
    pub exit: Exit,
    pub message: String,
}

impl ExitError {
    pub fn new(exit: Exit, message: impl Into<String>) -> Self {
        Self {
            exit,
            message: message.into(),
        }
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Exit::Usage, message)
    }
}

impl fmt::Display for ExitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExitError {}

/// Find the exit code for an error chain: the first [`ExitError`] in the chain wins, otherwise 1.
pub fn exit_for(error: &anyhow::Error) -> Exit {
    error
        .chain()
        .find_map(|e| e.downcast_ref::<ExitError>())
        .map(|e| e.exit)
        .unwrap_or(Exit::Error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_code_is_found_in_the_error_chain() {
        let err =
            anyhow::Error::new(ExitError::new(Exit::Blocked, "conflicts")).context("push failed");
        assert_eq!(exit_for(&err), Exit::Blocked);
        assert_eq!(exit_for(&anyhow::anyhow!("plain")), Exit::Error);
    }
}
