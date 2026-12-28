# ADR-0021: Small implementation decisions

- Status: Accepted
- Date: 2026-12-28
- Deciders: hxmn

## Context

`docs/CONVENTIONS.md` rule 7 allows a one-line comment only where a technical decision matters, with
a link to its ADR, and collects the trivial decisions in one ADR. This is that ADR. Unlike the
others it grows: add an entry when a code comment needs one.

## Decision

### Errors and locks

- **Poisoned locks are used anyway** where the data stays valid after a panic: the captured log
  lines and the pull progress view.
- **Progress templates fall back** to the default style instead of panicking. They are literals, and
  the test `progress_templates_are_valid` checks them.
- **`ApiError::Transport.cause` is not a `#[source]`**, because the message already includes the
  cause and it would be printed twice.

### Requests

- **429 is retried for every method**: GitLab refused the request before processing it. Other
  statuses are retried only for idempotent methods.
- **Delays have up to 25% jitter**, so parallel clients don't retry in lockstep.
- **An HTML answer gets its own message.** The GitLab API always answers JSON, so HTML comes from a
  proxy, a login page or a server that is not GitLab.
- **A disabled package registry is not an error** in `gled remove packages`: there is nothing to
  delete.
- **First syncs are written in chunks of 200**, so they don't hold one giant transaction.

### Files

- **Lists are rewritten only when every entry was pushed.** Otherwise the local file stays, so the
  failed edits are not lost.

### Terminal output

- **The bar's text is set before its numbers**, so no frame shows new numbers with an old label.
- **Spinners clear when dropped**, so an early return leaves no stale line above the error.
- **`gled job log --follow` reads once more** after the job finished, because output can arrive
  together with the final status.

### `gled follow`

- **At most 16 databases are open.** Each holds 3 file descriptors (database, WAL, shared memory)
  and macOS allows 256 per process. For the same reason only one is open at a time at startup
  (PLAN-0024).
- **`--since` bounds the feed on every poll until the first event.** Bounding only the first poll
  made a quiet start fetch 500 old events next (PLAN-0025).
- **Events are sorted by time.** One poll mixes the feed, pipelines and jobs, and a late event goes
  to its place, not to the top (PLAN-0025).
- **Job-log watchers live outside the engine**, so a log opens while a slow poll runs. Other
  commands wait for the poll (PLAN-0023).
- **Job logs are joined before carriage returns are stripped.** The runner breaks a line after `\r`
  too: `section_start:…\r`, a newline, then `…+\e[0Kheader`.
- **Nothing is written to stderr while the TUI runs.** It would garble the screen, so diagnostics go
  to the debug pane (`d`).
- **Copying uses OSC 52**, which also works over SSH.
- **30 s of WebSocket silence means a dead connection**, because GitLab pings every 3 s.

### Tests

- **The e2e tests run one at a time.** They change the same project, so the freshness checks would
  rightly see each other's changes.

## Consequences

- The code stays readable without losing the reasons, at the price of one more place to look.

## Alternatives considered

- One ADR per decision. Rejected: too much overhead for a line or two each.
