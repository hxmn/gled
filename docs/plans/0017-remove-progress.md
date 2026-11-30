# Plan 0017: progress output for `gled remove`

- Status: Done (0.17.0, 2026-11-30)
- Milestone: ad hoc (feature)
- Target version: 0.17.0
- Related ADRs: ADR-0009 (remote mutation safety), ADR-0011 (tests)

## Goal

`gled remove artifacts|packages` lists every job (or package) of every project before it can show
the preview. On a project with many jobs that takes minutes, and the command printed nothing
until the end, so it looked hung. It now shows progress on stderr while it works:

- While scanning: which project (`[2/15]` in a group or instance root), what it is listing, and
  how many jobs/packages and pages it has fetched so far, plus the elapsed time.
- While sizing packages: `sizing packages 3/40`.
- While deleting: a bar with `deleted/total`, the current project, elapsed time and ETA.

## Key decisions

- `--silent`: the owner was asked whether to add it as an alias of `-q/--quiet` or as a
  remove-only flag, and answered to drop it. The existing global `-q/--quiet` ("only print errors
  on stderr") hides the progress output.
- Progress is shown only when stderr is a terminal and neither `--json` nor `-q` is set, like the
  `gled pull` spinner. Scripts and CI see no change. Small, reversible: no ADR.

## Design

- `src/cli/progress.rs` (new): `enabled(ctx)` (TTY, not `--json`, not `-q`) and the
  `spinner`/`bar` constructors. `cli/pull.rs` uses `enabled` instead of its own check.
- `src/remove/mod.rs`: `delete_artifacts`, `delete_packages` and `package_sizes` take an
  `on_item: &(dyn Fn() + Sync)` callback, called once per finished item. Library code still never
  prints.
- `src/cli/remove.rs`: job and package listing go page by page (`Pager::next_page`) and update
  the spinner; the deletion loop drives a bar sized to the total candidate count. Every bar is
  cleared before the preview, the confirmation prompt and the result are printed.
- No endpoint, config, schema or JSON-shape changes.

## Steps

1. Progress helper module; switch `pull` to it.
2. Callbacks in `remove/`; page-by-page listing and bars in `cli/remove.rs`.
3. Tests, changelog, version 0.17.0, README/AGENTS template note.

## Tests

- Unit (wiremock, `src/remove/mod.rs`): `delete_artifacts` and `package_sizes` call `on_item`
  once per candidate.
- Existing `tests/cli_remove.rs` (non-TTY) still pass unchanged: no progress in output.
- `progress::tests::templates_are_valid`: every indicatif template used parses.
- Manual, under a pseudo-terminal (`script -qefc`) against a wiremock GitLab with delayed
  responses: the scan spinner, the delete bar (fits 80 columns, message truncated), and nothing
  with `-q`.

## Acceptance criteria

- [x] `gled remove artifacts --dry-run --older-than 30d` in a terminal shows what it is doing.
- [x] `-q`, `--json` and non-TTY stderr show no progress.
- [x] `scripts/check.sh` passes.

## Out of scope

- Making the scan itself faster (it pages through every job of the project, because keeping the
  latest successful pipeline per ref needs the newest jobs too).

## Also in 0.17.0

`scripts/check.sh` failed on `main` before this work because of new RustSec advisories. The owner
chose to fix them first, as separate commits: rusqlite 0.41.1 (bundled SQLite CVE), tokio 1.53.3,
ctutils 0.4.4, url 2.5.9 (a 9-day-old security fix, now listed in `SECURITY_FIXES` in
`scripts/crate-age.sh`), async-executor 1.14.1 (1.14.0 yanked), and a `deny.toml` ignore for the
humantime "unmaintained" notice. Follow-up: move duration parsing from humantime to jiff, which
changes the accepted syntax, so it needs its own change.
