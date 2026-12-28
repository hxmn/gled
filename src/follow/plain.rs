//! Non-TTY output of `gled follow`: one line per event, or NDJSON with `--json`.

use std::io::Write;

use super::{FollowEvent, local_time};

/// `14:02:29 job      failed   gled-e2e/web  test:unit #9123 failed · main · 2m13s  https://…`
pub fn line(event: &FollowEvent) -> String {
    let mut s = format!(
        "{} {:<8} {:<8} {}  {}",
        local_time(&event.at),
        event.kind.name(),
        event.state.word(),
        event.project,
        event.summary
    );
    if let Some(u) = &event.url {
        s.push_str("  ");
        s.push_str(u);
    }
    s
}

/// Print events to stdout; returns `false` once stdout is closed.
pub fn print(events: &[FollowEvent], json: bool) -> bool {
    let mut out = std::io::stdout().lock();
    for e in events {
        let text = if json {
            serde_json::to_string(e).unwrap_or_default()
        } else {
            line(e)
        };
        if writeln!(out, "{text}").is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}
