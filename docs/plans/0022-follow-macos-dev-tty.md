# Plan 0022: `gled follow` panics on macOS with "reader source not set"

- Status: Done (0.19.3, 2026-12-05)
- Milestone: ad hoc (bug fix)
- Target version: 0.19.3
- Related ADRs: ADR-0013 (dependencies)

## Goal

The owner reported that `gled follow` on macOS (0.19.2) panics before drawing anything:

```text
thread 'main' panicked at …/crossterm-0.29.0/src/event/read.rs:39:30:
reader source not set
```

After the fix the TUI starts on such terminals. If keyboard input really can't be read, `follow`
prints a warning and falls back to the plain event stream instead of panicking.

## Cause

`cli/follow.rs` picks the TUI when stdin and stdout are terminals. `tui::run` then calls
`EventStream::new()`, which creates crossterm's global event reader. On Unix the default reader
registers the tty fd with mio. On macOS that means kqueue, and kqueue rejects `EVFILT_READ` on a
descriptor opened from `/dev/tty` (`EINVAL`). `isatty()` is still true for such a descriptor. Some
terminals, multiplexers and launchers hand programs exactly that kind of stdin (see yazi #1316,
helix #5350, shelbi #1185). The reader is then stored without a source, and
`EventStream::new()` → `InternalEventReader::waker()` does `.expect("reader source not set")`.

## Key decisions

None that need the owner: this is a bug fix with no format, DB or security impact.

- Enable crossterm's `use-dev-tty` feature. It swaps the mio source for one that uses
  `filedescriptor::poll`, which is implemented with `select()` on macOS and so works with
  `/dev/tty`. On Linux it uses `poll()`. `filedescriptor` 0.8.3 (2024) is already in `Cargo.lock`
  and passes the 14-day rule. It is a small transitive crate behind an existing dependency, so no
  ADR is needed (ADR-0013 asks for one only for significant new dependencies).
- Defence in depth: probe the reader with `crossterm::event::poll(Duration::ZERO)` before entering
  the TUI. That call returns an error instead of panicking when the source is missing. On error,
  `follow` warns (`warning: cannot read keys from this terminal (…); showing the plain stream`)
  and uses the plain mode, which is what non-terminal output already gets.

Found while verifying: `cargo deny` failed on `main` because upstream yanked `pin-project-lite`
0.2.17 (every 0.2.x release before the soundness fix 0.2.19, published 2026-12-02). The owner
approved 0.2.19 under ADR-0013's security-fix exception. It lands in its own lockfile-only commit
before this fix.

## Design

- `Cargo.toml`: `crossterm` features `["event-stream", "use-dev-tty"]`.
- `follow/tui/mod.rs`: `pub fn input_available() -> std::io::Result<()>`, which wraps the probe.
- `cli/follow.rs`: a pure `choose_mode(json, stdin_tty, stdout_tty, probe) -> Mode` decides
  between the TUI and plain mode (and the warning). It runs only when the TUI would otherwise be
  picked, so `--json` and pipes never touch the tty.

## Steps

1. Enable `use-dev-tty`. Check that `cargo deny` and `crate-age` pass.
2. Add the probe and `choose_mode`, with unit tests.
3. Release 0.19.3: `Cargo.toml`, `CHANGELOG.md`, `Cargo.lock`.

## Tests

- Unit: `choose_mode` picks plain mode for `--json` and for non-terminals without probing. It
  picks the TUI when the probe succeeds, and plain mode with a warning when the probe fails.
- Unit: `input_available()` returns without panicking in the test environment, whether or not a
  tty is present. Before the fix the equivalent `EventStream::new()` panicked without one.
- Manual on macOS (owner): `gled follow` in the terminal that panicked.

## Acceptance criteria

- [x] `gled follow` doesn't panic when crossterm can't create its input source.
- [ ] macOS terminals whose stdin is a `/dev/tty` descriptor get the TUI (verified on Linux with stdin from `/dev/tty`; macOS check pending with the owner).
- [x] `scripts/check.sh` passes.

## Out of scope

- Reproducing the kqueue failure in CI: it needs macOS and a `/dev/tty` stdin.
