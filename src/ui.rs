//! Interactive prompts. Every prompt has a flag equivalent; with `--no-input` (or without a TTY)
//! callers must not prompt.

use std::io::IsTerminal;

use anyhow::{Context as _, Result};

/// Whether prompting is allowed: not `--no-input`, and stdin + stderr are terminals.
pub fn interactive(no_input: bool) -> bool {
    !no_input && std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

pub fn text(prompt: &str, default: Option<&str>, help: Option<&str>) -> Result<String> {
    let mut p = inquire::Text::new(prompt);
    if let Some(d) = default {
        p = p.with_default(d);
    }
    if let Some(h) = help {
        p = p.with_help_message(h);
    }
    p.prompt().context("prompt aborted")
}

pub fn password(prompt: &str) -> Result<String> {
    inquire::Password::new(prompt)
        .without_confirmation()
        .with_display_mode(inquire::PasswordDisplayMode::Masked)
        .prompt()
        .context("prompt aborted")
}

pub fn confirm(prompt: &str, default: bool) -> Result<bool> {
    inquire::Confirm::new(prompt)
        .with_default(default)
        .prompt()
        .context("prompt aborted")
}

/// Choose one of `options` (fuzzy-filterable); returns the index.
pub fn select<T: std::fmt::Display>(prompt: &str, options: Vec<T>) -> Result<usize> {
    let labels: Vec<String> = options.iter().map(ToString::to_string).collect();
    let choice = inquire::Select::new(prompt, labels.clone())
        .with_page_size(15)
        .prompt()
        .context("prompt aborted")?;
    Ok(labels.iter().position(|l| *l == choice).unwrap_or(0))
}
