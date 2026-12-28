//! The interactive `gled follow` screen (PLAN-0015): a live activity stream with filter chips,
//! jump labels, job log tabs and confirmed actions.

pub mod app;
pub mod labels;
pub mod theme;
mod ui;

use std::io::Write;
use std::time::Duration;

use crossterm::event::{Event, EventStream};
use futures_util::StreamExt;
use tokio::sync::mpsc;

pub use app::{App, Effect, Setup};

use super::engine::{Command, Message};

/// Check that crossterm can read keys from this terminal.
///
/// crossterm creates its global input reader once. If that fails (for example kqueue refusing a
/// `/dev/tty` descriptor on macOS without the `use-dev-tty` feature), `EventStream::new()` panics
/// with "reader source not set", while `event::poll` returns this error instead (PLAN-0022).
pub fn input_available() -> std::io::Result<()> {
    crossterm::event::poll(Duration::ZERO).map(|_| ())
}

/// Run the TUI until `q`, Ctrl-C or `stop_after`.
pub async fn run(
    mut app: App,
    mut messages: mpsc::Receiver<Message>,
    commands: mpsc::Sender<Command>,
    stop_after: Option<Duration>,
) -> anyhow::Result<()> {
    // Writing to stderr would garble the screen (ADR-0021).
    crate::logging::capture::start();
    let mut terminal = ratatui::init();
    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let stop = async {
        match stop_after {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(stop);
    let result = loop {
        app.push_debug(crate::logging::capture::take());
        if let Err(e) = terminal.draw(|f| ui::draw(f, &mut app)) {
            break Err(e.into());
        }
        tokio::select! {
            _ = &mut stop => break Ok(()),
            ev = events.next() => match ev {
                Some(Ok(Event::Key(k))) => app.on_key(k),
                Some(Ok(_)) => {}
                Some(Err(e)) => break Err(e.into()),
                None => break Ok(()),
            },
            msg = messages.recv() => match msg {
                Some(m) => {
                    app.on_message(m);
                    while let Ok(m) = messages.try_recv() {
                        app.on_message(m);
                    }
                }
                None => break Ok(()),
            },
            _ = tick.tick() => app.on_tick(),
        }
        for c in std::mem::take(&mut app.outbox) {
            let _ = commands.send(c).await;
        }
        for e in std::mem::take(&mut app.effects) {
            if let Err(msg) = effect(&e) {
                app.toast(msg, false);
            }
        }
        if app.quit {
            break Ok(());
        }
    };
    ratatui::restore();
    crate::logging::capture::stop();
    result
}

fn effect(effect: &Effect) -> Result<(), String> {
    let mut out = std::io::stdout();
    match effect {
        Effect::Bell => {
            let _ = out.write_all(b"\x07");
        }
        Effect::Copy(text) => {
            // OSC 52 reaches the clipboard over SSH too (ADR-0021).
            let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
        }
        Effect::Open(url) => {
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            std::process::Command::new(opener)
                .arg(url)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| format!("cannot run {opener}: {e}"))?;
        }
    }
    let _ = out.flush();
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        s.push(ALPHABET[(n >> 18) as usize & 63] as char);
        s.push(ALPHABET[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

#[cfg(test)]
mod tests;
