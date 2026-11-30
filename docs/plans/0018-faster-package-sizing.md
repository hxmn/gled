# Plan 0018: faster package sizing in `gled remove packages`

- Status: Done (0.17.1, 2026-11-30)
- Milestone: ad hoc (performance fix)
- Target version: 0.17.1
- Related ADRs: ADR-0006 (local data model), ADR-0009 (remote mutation safety)

## Goal

`gled remove packages` sized each candidate with one paginated `package_files` request, one after
another. On a project with 6452 old packages that took most of an hour (`sizing packages
194/6452` after 2 minutes). Sizing becomes near-instant for pulled workspaces and up to
`api.concurrency` times faster for the rest.

## Key decisions

- Sizes come from the local `packages.size` column (written by every `gled pull`; package
  metadata is always synced) when the package is in the DB. Only missing packages are fetched.
  Sizes are informational: they appear in the preview and the "freed" total, and never affect
  which packages are deleted. A size can be stale if files were added to a package version
  after the last pull. Small and reversible, so no ADR; the preview says how many sizes came
  from the last pull.
- No `--no-sizes` flag: with the local sizes it would save nothing on a pulled workspace.

## Design

- `src/remove/mod.rs`:
  - `local_package_sizes(store) -> HashMap<i64, u64>` reads `packages.size`.
  - `package_sizes(client, pid, candidates, known, on_item) -> SizeSource` fills sizes from
    `known` and fetches the rest concurrently (a `JoinSet`, bounded by the client's per-host
    semaphore). `SizeSource { local, fetched }` counts both.
- `src/cli/remove.rs`: passes the local sizes; the preview adds
  `sizes: N from the last pull, M fetched` when any came from the DB.
- Endpoint unchanged: <https://docs.gitlab.com/api/packages/#list-package-files>.
- JSON output unchanged.

## Tests

- `package_sizes_reports_each_package` (wiremock): fetched sizes and one `on_item` per package.
- New: known sizes are used without any request (wiremock `.expect(0)`), mixed with a fetched one.
- `packages_preview_uses_sizes_from_last_pull`: after `pull`, the preview makes no `package_files`
  requests and says `sizes: 1 from the last pull, 0 fetched`.

## Acceptance criteria

- [x] A pulled workspace sizes packages without `package_files` requests.
- [x] Missing sizes are fetched concurrently.
- [x] `scripts/check.sh` passes.
