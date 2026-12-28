//! Progress indicators on stderr (spinners and bars). Shown only on a terminal, and never with
//! `--json` or `-q`, so scripts and CI see no change.

use std::io::IsTerminal;
use std::time::Duration;

use indicatif::{ProgressBar, ProgressFinish, ProgressStyle};

use super::CommandContext;

/// Whether progress output is wanted: stderr is a terminal, and neither `--json` nor `-q`.
pub fn enabled(cx: &CommandContext) -> bool {
    !cx.out.json && !cx.global.quiet && std::io::stderr().is_terminal()
}

/// A ticking spinner showing `msg`, or `None` when progress is disabled.
pub fn spinner(cx: &CommandContext, template: &str, text: &str) -> Option<ProgressBar> {
    if !enabled(cx) {
        return None;
    }
    // Clearing on drop leaves no stale line above an error (ADR-0021).
    let pb = ProgressBar::new_spinner().with_finish(ProgressFinish::AndClear);
    pb.set_style(style(template));
    pb.set_message(text.to_string());
    pb.enable_steady_tick(Duration::from_millis(120));
    Some(pb)
}

/// A bar of `len` steps showing `msg`, or `None` when progress is disabled.
pub fn bar(cx: &CommandContext, len: u64, template: &str, text: &str) -> Option<ProgressBar> {
    if !enabled(cx) {
        return None;
    }
    let pb = ProgressBar::new(len).with_finish(ProgressFinish::AndClear);
    pb.set_style(bar_style(template));
    pb.set_message(text.to_string());
    pb.enable_steady_tick(Duration::from_millis(120));
    Some(pb)
}

/// The style for a bar template (shared progress characters).
pub fn bar_style(template: &str) -> ProgressStyle {
    style(template).progress_chars("=> ")
}

/// The style for a template, falling back to the default spinner on a bad template.
pub fn style(template: &str) -> ProgressStyle {
    // Templates are tested literals, so a bad one falls back instead of panicking (ADR-0021).
    ProgressStyle::with_template(template).unwrap_or_else(|_| ProgressStyle::default_spinner())
}

#[cfg(test)]
mod tests {
    #[test]
    fn progress_templates_are_valid() {
        for t in [
            super::super::pull::SPIN,
            super::super::pull::BAR,
            super::super::remove::SCAN,
            super::super::remove::DELETE,
        ] {
            assert!(indicatif::ProgressStyle::with_template(t).is_ok(), "{t}");
        }
    }
}
