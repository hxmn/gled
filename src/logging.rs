//! Diagnostics via `tracing`, written to stderr.
//!
//! The level comes from `-v`/`-q` (warn by default); `GLED_LOG` (an env-filter directive such as
//! `gled=debug`) overrides it.
//!
//! Full-screen UIs call [`capture::start`]: stderr output pauses (it would garble the screen) and
//! gled's debug events (warnings from other crates) collect in a bounded buffer that the UI drains
//! with [`capture::take`] (plan 0023).

use std::io::IsTerminal;
use std::sync::atomic::Ordering;

use tracing::subscriber::Interest;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{DynFilterFn, LevelFilter};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Install the global subscriber. `verbosity`: -1 = quiet, 0 = default, 1.. = more.
pub fn init(verbosity: i8) {
    let level = match verbosity {
        i8::MIN..=-1 => "error",
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    let filter = std::env::var("GLED_LOG")
        .ok()
        .filter(|s| !s.is_empty())
        .and_then(|s| EnvFilter::try_new(s).ok())
        .unwrap_or_else(|| EnvFilter::new(format!("gled={level},warn")));
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(capture::stderr_writer)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(false)
        .with_filter(filter);
    let wanted =
        DynFilterFn::new(|meta, _| capture::ON.load(Ordering::Relaxed) && capture::wanted(meta))
            .with_callsite_filter(|meta| {
                if capture::wanted(meta) {
                    Interest::sometimes()
                } else {
                    Interest::never()
                }
            })
            .with_max_level_hint(LevelFilter::DEBUG);
    let _ = tracing_subscriber::registry()
        .with(stderr)
        .with(capture::Capture.with_filter(wanted))
        .try_init();
}

pub mod capture {
    //! The in-memory sink behind the `gled follow` debug pane.

    use std::collections::VecDeque;
    use std::fmt::Write as _;
    use std::io::Write;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tracing::field::{Field, Visit};
    use tracing::{Event, Level, Metadata, Subscriber};
    use tracing_subscriber::layer::Context;

    /// Lines kept until the UI takes them.
    pub const CAPACITY: usize = 2000;

    pub(super) static ON: AtomicBool = AtomicBool::new(false);
    static BUF: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

    /// Capture events and pause stderr output.
    pub fn start() {
        ON.store(true, Ordering::Relaxed);
    }

    /// Stop capturing and resume stderr output; drops lines not taken.
    pub fn stop() {
        ON.store(false, Ordering::Relaxed);
        buf().clear();
    }

    /// The captured lines since the last call, oldest first.
    pub fn take() -> Vec<String> {
        buf().drain(..).collect()
    }

    fn buf() -> std::sync::MutexGuard<'static, VecDeque<String>> {
        // A panic while holding the lock leaves plain strings behind; keep using them.
        BUF.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn push(line: String) {
        let mut b = buf();
        if b.len() >= CAPACITY {
            b.pop_front();
        }
        b.push_back(line);
    }

    /// gled's own events down to debug; other crates' warnings and errors.
    pub(super) fn wanted(meta: &Metadata<'_>) -> bool {
        let level = *meta.level();
        if meta.target().starts_with("gled") {
            level <= Level::DEBUG
        } else {
            level <= Level::WARN
        }
    }

    /// stderr, or nothing while capturing.
    pub(super) fn stderr_writer() -> Box<dyn Write> {
        if ON.load(Ordering::Relaxed) {
            Box::new(std::io::sink())
        } else {
            Box::new(std::io::stderr())
        }
    }

    /// `11:10:22.123 DEBUG GET https://… -> 200 (84 ms)`.
    pub fn format_line(time: &str, level: &Level, message: &str, fields: &str) -> String {
        format!("{time} {:<5} {message}{fields}", level.as_str())
    }

    #[derive(Default)]
    struct Fields {
        message: String,
        rest: String,
    }

    impl Visit for Fields {
        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "message" {
                self.message = value.to_string();
            } else {
                let _ = write!(self.rest, " {}={value}", field.name());
            }
        }

        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.message = format!("{value:?}");
            } else {
                let _ = write!(self.rest, " {}={value:?}", field.name());
            }
        }
    }

    pub(super) struct Capture;

    impl<S: Subscriber> tracing_subscriber::Layer<S> for Capture {
        fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
            let mut f = Fields::default();
            event.record(&mut f);
            let time = jiff::Zoned::now().strftime("%H:%M:%S%.3f").to_string();
            push(format_line(
                &time,
                event.metadata().level(),
                &f.message,
                &f.rest,
            ));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn line_format() {
            assert_eq!(
                format_line("11:10:22.123", &Level::DEBUG, "GET /x -> 200", " job=7"),
                "11:10:22.123 DEBUG GET /x -> 200 job=7"
            );
            assert_eq!(
                format_line("11:10:22.123", &Level::WARN, "slow", ""),
                "11:10:22.123 WARN  slow"
            );
        }

        #[test]
        fn time_format_has_milliseconds() {
            let t = jiff::civil::date(2026, 12, 5)
                .at(11, 10, 22, 123_456_789)
                .strftime("%H:%M:%S%.3f")
                .to_string();
            assert_eq!(t, "11:10:22.123");
        }

        #[test]
        fn buffer_is_bounded_and_drained() {
            // The buffer is global: this is the only test that touches it.
            take();
            for i in 0..CAPACITY + 5 {
                push(format!("line {i}"));
            }
            let lines = take();
            assert_eq!(lines.len(), CAPACITY);
            assert_eq!(lines[0], "line 5");
            assert!(take().is_empty());
        }
    }
}
