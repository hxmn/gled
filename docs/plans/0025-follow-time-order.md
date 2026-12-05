# Plan 0025: `gled follow` shows old events above new ones

- Status: Done (0.20.2, 2026-12-05)
- Milestone: ad hoc (bug fix)
- Target version: 0.20.2
- Related ADRs: ADR-0016 (follow), plan 0015

## Goal

The owner's screenshot (group workspace, 0.20.1) shows the stream out of time order: today's
pipelines and jobs at 13:23, then MRs and pushes at 18:42…15:07 (from an earlier day), then
pipelines at 11:23…10:46. After the fix only events inside `--since` show at start, rows stay in
time order, and rows from another day show their date.

## Causes

1. The engine applied the `--since` cutoff (and the `after` filter) to the activity feed only on
   the first poll. The high-water mark comes from the first feed event seen. When nothing happened
   in the window, the mark stayed unset, and the second poll fetched the feed unbounded: up to 5
   pages of old events.
2. The TUI appended each batch on top, so anything arriving late, legitimately or not, showed
   above newer rows.
3. `HH:MM:SS` alone hides that a row is from another day.

## Key decisions

None that need the owner (bug fixes).

- The cutoff applies until the high-water mark is set, not only on the first poll.
- Rows are inserted at their place by timestamp (binary search, rows are kept sorted). An
  unparsable timestamp goes on top, as before.
- A row from another day (local time zone) shows `Oct 21 18:42`. The time column widens to fit
  only while such a row is on screen.

## Tests

- Engine (wiremock): a feed that only has events older than the cutoff yields no events over four
  polls (it used to after the first).
- App: a late, older event lands below newer ones. `time()` formats today and another day.
- Snapshot: a row from another day widens the time column.

## Acceptance criteria

- [x] Old feed events don't appear after a quiet start.
- [x] The stream is in time order.
- [x] `scripts/check.sh` passes.
