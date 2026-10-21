# Plan 0011: M9 — Analysis: `gled sql` and reports

- Status: Done
- Milestone: M9 (plan 0001)
- Target version: 0.10.0
- Related ADRs: ADR-0006

## Goal

Offline analysis of the synced data:

- `gled sql` runs read-only SQL over the workspace database. Stable `v_*` views are documented in
  `docs/schema.md`.
- `gled report mr-flow|issues|ci|storage` print ready-made reports as table, CSV or JSON.

In group and instance roots both aggregate over the child projects and add a `project` column.

## Key decisions

Covered by ADR-0006: the views are the public contract and base tables may change. Implementation
details picked here:

- **Views** (migration `0004_views.sql`):
  - `v_merge_requests`
  - `v_mr_flow`: first review is the first non-system note by someone other than the author
  - `v_issues`
  - `v_notes`
  - `v_pipelines`
  - `v_jobs`
  - `v_artifacts`: non-trace files only
  - `v_packages`

  Durations are computed with `julianday()` and expressed in hours or days.
- **`docs/schema.md`** is generated from the live views (`PRAGMA table_info`) plus a description
  per view kept in code. A test keeps it in sync (`GLED_UPDATE_DOCS=1`).
- **`gled sql`.**
  - It opens the database with `SQLITE_OPEN_READ_ONLY` and `PRAGMA query_only=ON`, so writes fail
    with SQLite's error.
  - The query comes from the argument, or from stdin when the argument is `-` or missing.
  - Output is `--format table|csv|json` (`--json` implies json). Blobs are rendered as
    `<N bytes>`.
  - `--schema` lists the views and their columns.
- **Reports.** Each report is a list of named tables. `--since DURATION` limits the period
  (default `90d`).
  - `mr-flow`:
    - `weekly`: merged, median and p90 hours to merge, median hours to first review
    - `open`: open MRs with age, days since the last update, and reviewers; a `stale` column marks
      MRs older than 14 days
    - `reviewers`: open MRs per reviewer
  - `issues`:
    - `weekly`: opened and closed
    - `open_age`: age buckets <7d, 7–30d, 30–90d, >90d
    - `labels`: open issues per label
  - `ci`:
    - `weekly`: pipelines, success rate, median and p90 duration
    - `jobs`: per job name — runs, failure rate, median duration, median queue time
    - `flaky`: job names that failed and later succeeded on the same SHA
    - `stages`: average duration per stage
    - `--ref` filters by ref.
  - `storage`:
    - `artifacts_by_age`: 0–7d, 7–30d, 30–90d, >90d
    - `artifacts_by_job`
    - `artifacts_by_ref`
    - `packages_by_name`
    - `would_free`: what `gled remove … --older-than 7d/30d/90d` would delete, an approximation
      that ignores the keep-latest rules and is labelled as such
  - Percentiles (median, p90) are computed in Rust from the per-item values.
- **CSV.** RFC 4180 quoting. Each table is preceded by a `# <table>` line and followed by a blank
  line.
- **Group and instance roots.** `sql` and `report` run per child and prepend a `project` column.

## Design

- `src/store/migrations/0004_views.sql`.
- `src/report/mod.rs`: `Table { name, columns, rows: Vec<Vec<Value>> }`, `query(store, sql,
  params) -> Table`, the formatters `render_table`, `render_csv` and `render_json`, and the
  percentile helpers.
- `src/report/{mr_flow,issues,ci,storage}.rs`, plus `src/report/schema.rs` for view docs and
  `docs/schema.md` generation.
- `src/cli/sql.rs` and `src/cli/report.rs`.

## Tests

- Unit tests: percentiles, CSV quoting, value rendering.
- Every view selects without error on an empty DB, and on the fixture-pulled DB.
- `docs/schema.md` is up to date.
- Report numbers against a hand-built DB with known values: hours to merge, first review,
  success rate, flaky detection, age buckets and storage sums. Insta snapshots cover the human
  output.
- CLI tests: `sql` in table, csv and json; a write statement fails; `--schema`; stdin input; a
  root aggregates its children with a `project` column.

## Acceptance criteria

- [x] `scripts/check.sh` passes.
- [x] Views are documented, and the docs are checked by a test.
- [x] Version 0.10.0, with a changelog entry, the AGENTS template and README updated.
