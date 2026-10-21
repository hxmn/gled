//! All user-facing output goes through here: human text vs `--json`, color, broken pipes.

use std::io::{self, IsTerminal, Write};

use serde::Serialize;

/// `--color` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum ColorChoice {
    #[default]
    Auto,
    Always,
    Never,
}

/// Resolve `--color` against `NO_COLOR` and whether stdout is a terminal.
pub fn use_color(choice: ColorChoice) -> bool {
    match choice {
        ColorChoice::Always => true,
        ColorChoice::Never => false,
        ColorChoice::Auto => {
            std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) && io::stdout().is_terminal()
        }
    }
}

/// Output settings for one command run.
#[derive(Debug, Clone)]
pub struct Output {
    pub json: bool,
    pub color: bool,
}

impl Output {
    pub fn new(json: bool, color: ColorChoice) -> Self {
        Self {
            json,
            color: use_color(color),
        }
    }

    /// Print text to stdout, adding a trailing newline if missing.
    pub fn text(&self, s: &str) -> io::Result<()> {
        let mut out = io::stdout().lock();
        let res = if s.ends_with('\n') {
            out.write_all(s.as_bytes())
        } else {
            writeln!(out, "{s}")
        };
        ignore_broken_pipe(res.and_then(|()| out.flush()))
    }

    /// Print a value as pretty JSON to stdout.
    pub fn json<T: Serialize + ?Sized>(&self, value: &T) -> io::Result<()> {
        let s = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
        self.text(&s)
    }
}

/// Treat a closed stdout (e.g. `gled ... | head`) as success.
fn ignore_broken_pipe(res: io::Result<()>) -> io::Result<()> {
    match res {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}
