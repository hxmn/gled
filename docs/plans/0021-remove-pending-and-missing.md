# Plan 0021: `remove packages --all` survives packages GitLab is purging

- Status: Done (0.19.1, 2026-11-30)
- Milestone: ad hoc (bug fix)
- Target version: 0.19.1
- Related ADRs: ADR-0019 (decisions), ADR-0018, ADR-0009

## Goal

Owner's report against 0.18.0: `gled remove packages --older-than 14d --all [--yes|--dry-run]`
stopped at the first `package_files` 404 (a `pending_destruction` package that GitLab was
purging) and deleted nothing. A retry failed on another id. After the fix the run finishes:
pending packages are reported, not handled; vanished packages are reported as gone; other sizing
errors leave the size unknown and make the exit code 4.

## Key decisions

The owner's report specified the behaviour (no pending candidates, 404 = already gone, keep going,
non-zero exit on real failures). Recorded in ADR-0019, which amends ADR-0018. Found while fixing:
pending packages also used up `--keep-latest` slots, so they are now left out of the ranking.

## Design

- `remove/mod.rs`:
  - `select_packages`: `pending_destruction` packages are counted in `already_pending` and left
    out of grouping, keep-latest and candidates.
  - `PackageIssue { package_id, name, version, status, error }`; `PackageSelection` gains
    `already_pending`, `gone`, `size_unknown`.
  - `package_sizes(client, pid, &mut PackageSelection, known, on_item) -> SizeSource` never
    fails: a 404 moves the candidate to `gone`, other errors go to `size_unknown`.
  - `delete_all`: a 404 goes to the new `Deleted::gone`, not to `failed`.
- `cli/remove.rs`: preview lines for pending, gone and unknown sizes (id, name, version, status,
  error); result lines for gone; exit 4 when `size_unknown` is non-empty or a deletion failed.
- Endpoints unchanged: <https://docs.gitlab.com/api/packages/#list-package-files>,
  <https://docs.gitlab.com/api/packages/#delete-a-project-package>.

## Tests

- Unit: pending packages are excluded from keep-latest and candidates, and counted.
- wiremock (library): `package_sizes` with a 404 (gone), a 400 (unknown) and a 200 in one batch.
- wiremock (CLI): `packages_all_survives_packages_being_purged` (the owner's scenario: pending
  package newer than everything, a hidden candidate whose files 404, a `DELETE` 404) and
  `packages_unknown_size_is_a_partial_failure` (a 400 on files gives exit 4). The scenario was run
  against the previous code first and failed with the reported error (`package_files … 404`).
- Not reproducible on the e2e GitLab: a package that is `pending_destruction` long enough to be
  listed. The e2e suite was rerun for regressions.

## Acceptance criteria

- [x] The owner's scenario (`--all`, pending packages vanishing) finishes and reports them.
- [x] One package's error never aborts the batch; real failures give exit 4.
- [x] `--keep-latest` ignores pending packages.
- [x] `scripts/check.sh` passes.
