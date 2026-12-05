# Plan 0023: `gled follow` debug pane and stricter job-log timeouts

- Status: Done (0.20.0, 2026-12-05)
- Milestone: ad hoc (owner request, bug fix)
- Target version: 0.20.0
- Related ADRs: ADR-0016 (follow), plan 0015

## Goal

The owner reported that, after 0.19.3, a job log tab in `gled follow` stayed on "fetching the log…"
indefinitely. They asked for a debug mode on `d` that shows more of what happens, and for stricter
timeouts, so that problems surface instead of hanging.

## Causes found

1. A failed job request leaves the tab stuck for good. On any error the watcher task showed a
   short toast and quit. The tab kept `loaded = false`, and reopening it did nothing because the
   finished task's handle stayed in `Engine::watched`.
2. One request could hang for minutes. `Client::send` retries up to 5 times, with a 30 s timeout
   and up to 30 s of backoff per attempt.
3. Opening a log waited for the poll. The engine read `WatchJob` only between polls. In a large
   group or instance workspace a poll takes long, so the log waited too.
4. Log requests compete with the poll for the 8 request slots, and nothing showed that.
5. A trace error was swallowed (`unwrap_or_default`) and shown as an empty log.
6. `tracing` output went to stderr while the TUI was drawn, which garbled the screen.

## Key decisions

The owner asked for the debug mode on `d` and for stricter timeouts. The rest are small,
reversible implementation choices:

- The debug pane shows `tracing` events (gled at debug level, everything else at warn) captured
  while the TUI runs. That reuses the existing request logs instead of adding a second channel.
  stderr output pauses while the TUI is up and resumes when it exits.
- The `follow` client uses a request timeout of `min(api.timeout, 15s)` and 2 attempts. A poll
  runs every few seconds anyway, so the next tick is the retry.
- Each job-log fetch (status plus trace) has a 15 s overall deadline. Transient errors (timeouts,
  transport errors, 5xx, 429) are retried every 3 s and shown in the tab. 401, 403 and 404 stop the
  watcher, and the tab says so. Opening the job again restarts it.

## Design

- `logging.rs`:
  - `init` builds a registry with the stderr `fmt` layer (EnvFilter as before, with a writer that
    drops output while paused) and a capture layer.
  - The capture layer's per-layer filter has a static callsite part (`gled*` at ≤ DEBUG, others
    at ≤ WARN) and a dynamic part (capture on).
  - `pub mod capture`: `start()` (capture on, stderr paused), `stop()`, `take() -> Vec<String>`
    (drains a bounded buffer of 2000 lines). Lines look like
    `HH:MM:SS.mmm LEVEL message key=value…`.
- `api/mod.rs`: debug events for slot waits over 100 ms, rate-limit throttling, transport
  errors, and `get_text` requests (like `send`).
- `session.rs`: `follow_client_options` (15 s cap, 2 attempts), used by `cli/follow.rs`.
- `follow/engine.rs`:
  - `Msg::LogError { job_id, error, retrying }`.
  - The watcher wraps each fetch in `tokio::time::timeout(15s)`, classifies errors, logs each
    step at debug level, and no longer swallows trace errors.
  - `watch_job` replaces a finished watcher.
  - `run` polls inside a `select!` that handles `WatchJob` and `UnwatchJob` immediately and
    queues the other commands for after the poll.
  - Debug events at poll start and end (duration, events, requests) and for commands.
- `follow/tui/app.rs`:
  - `App.debug` (toggled by `d` in the stream and in the log panel) and `debug_lines` (bounded
    at 1000), with `push_debug`.
  - `Tab.error: Option<(String, bool)>`. Reopening a tab whose watcher stopped sends `WatchJob`
    again.
- `follow/tui/ui.rs`:
  - The debug pane takes the bottom third of the body, or at least 6 lines, and shows the newest
    lines.
  - `DEBUG` appears in the header.
  - The tab shows `⚠ error (retrying…)` instead of "fetching the log…".
  - Help and footer list `d`.
- `follow/tui/mod.rs`: `capture::start()` before the loop and `capture::stop()` after. Each loop
  pass drains captured lines into the app.

## Steps

1. Logging capture and stderr pause, with unit tests (line format, bounded buffer).
2. Client: debug events, and the follow client options.
3. Engine: command handling during the poll, watcher timeouts and errors, `LogError`.
4. TUI: debug pane, tab errors, re-watch, help, footer.
5. Docs (README keys, AGENTS template if needed) and release 0.20.0.

## Tests

- Unit (app): `d` toggles debug. `push_debug` stays bounded. `LogError` marks the tab and
  replaces "fetching". Reopening an errored tab re-sends `WatchJob`.
- Unit (ui/snapshot): the debug pane renders and the tab error line renders.
- Unit (logging): `take` drains, and the buffer stays bounded.
- wiremock (engine): the job endpoint returns 404, which gives `LogError { retrying: false }`.
  The job endpoint delays past the deadline, which gives `LogError { retrying: true }` (with a
  short deadline under test). `WatchJob` sent during a slow poll is served before the poll ends.
- Manual (owner, macOS): reproduce the stuck tab with `d` on and read the cause.

## Acceptance criteria

- [x] `d` shows a live debug pane with requests, durations, retries and watcher steps.
- [x] A job log never stays on "fetching the log…" without an explanation after 15 s.
- [x] Opening a log doesn't wait for a running poll.
- [x] `scripts/check.sh` passes.
- [ ] The owner finds the cause of the stuck tab on macOS with `d` (pending).

## Out of scope

- A persistent debug log file (`GLED_LOG` with `2>file` already covers the plain mode).
