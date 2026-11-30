//! Progress indicators on stderr (spinners and bars). Shown only on a terminal, and never with
//! `--json` or `-q`, so scripts and CI see no change.

use std::io::IsTerminal;
use std::time::Duration;

use indicatif::{ProgressBar, ProgressFinish, ProgressStyle};

use super::Ctx;

/// Whether progress output is wanted: stderr is a terminal, and neither `--json` nor `-q`.
pub fn enabled(ctx: &Ctx) -> bool {
    !ctx.out.json && !ctx.global.quiet && std::io::stderr().is_terminal()
}

/// A ticking spinner showing `msg`, or `None` when progress is disabled.
pub fn spinner(ctx: &Ctx, template: &str, msg: &str) -> Option<ProgressBar> {
    if !enabled(ctx) {
        return None;
    }
    // Cleared on drop too, so an early `?` return leaves no stale line above the error.
    let pb = ProgressBar::new_spinner().with_finish(ProgressFinish::AndClear);
    pb.set_style(style(template));
    pb.set_message(msg.to_string());
    pb.enable_steady_tick(Duration::from_millis(120));
    Some(pb)
}

/// A bar of `len` steps showing `msg`, or `None` when progress is disabled.
pub fn bar(ctx: &Ctx, len: u64, template: &str, msg: &str) -> Option<ProgressBar> {
    if !enabled(ctx) {
        return None;
    }
    let pb = ProgressBar::new(len).with_finish(ProgressFinish::AndClear);
    pb.set_style(bar_style(template));
    pb.set_message(msg.to_string());
    pb.enable_steady_tick(Duration::from_millis(120));
    Some(pb)
}

/// The style for a bar template (shared progress characters).
pub fn bar_style(template: &str) -> ProgressStyle {
    style(template).progress_chars("=> ")
}

/// The style for a template, falling back to the default spinner on a bad template.
pub fn style(template: &str) -> ProgressStyle {
    // Templates are string literals in this crate; a bad one is a programming error caught by
    // the `templates_are_valid` test, so fall back to the default style rather than panic.
    ProgressStyle::with_template(template).unwrap_or_else(|_| ProgressStyle::default_spinner())
}

#[cfg(test)]
mod tests {
    #[test]
    fn templates_are_valid() {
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
