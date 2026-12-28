# PLAN-0019: `gled remove packages --all` and `--ref`

- Status: Done (0.18.0, 2026-11-30)
- Milestone: ad hoc (feature)
- Target version: 0.18.0
- Related ADRs: ADR-0018 (decisions), ADR-0009 (remote mutation safety)

## Goal

After `gled remove packages --older-than 14d`, the GitLab UI still showed packages built on
branches other than master. Selection never filtered by branch. The packages that stayed were the
newest version of each package (`--keep-latest 1`), younger than the cutoff, protected (403), or
not returned by GitLab's default package listing (hidden, processing, pending_destruction,
versionless). This adds `--all` to list every package, shows which ref built each candidate, and
adds a `--ref GLOB` filter (with `!` to invert).

## Key decisions

Asked of the owner and recorded in ADR-0018: `--all` covers every status, and the preview gets a
`by ref` breakdown and `--ref GLOB`. Implementation choices (in ADR-0018 too): keep-latest before
the ref filter, `!` negation shared with `remove artifacts --ref`.

## Design

- `api/endpoints/write.rs`: `packages(pid, package_type, status, include_versionless)`.
  Endpoint: <https://docs.gitlab.com/api/packages/#for-a-project>.
- `remove/mod.rs`:
  - `RefFilter` (glob with optional leading `!`) used by artifacts and packages.
  - `PackageOpts.ref_glob`; `PackageCandidate` gains `git_ref` (`ref` in JSON) and `status`.
  - `package_ref(&Value)`: `pipeline.ref`, else `pipelines[0].ref`.
  - `merge_by_id(lists)`: de-duplicates package listings.
- `cli/remove.rs`: `--all` and `--ref` on `remove packages`; extra status listings; preview
  `by ref`, `by status`, ref on each candidate line.
- Docs: `docs/specs/SPEC-0001-gitlab-api.md` (default statuses, `include_versionless`, `pipeline`),
  `templates/AGENTS.md.tmpl`, README.

## Tests

- Unit: ref filter (match, `!` negation, no ref), keep-latest applied before `--ref`, ref
  extraction from `pipeline` / `pipelines`, merge de-duplication.
- Integration (wiremock): `--all` requests each status with `include_versionless=true` and merges
  them; `--ref` narrows candidates; preview shows `by ref`.
- e2e (GitLab 18.11): `remove packages --all --ref '!no-such-branch' --dry-run --json` is accepted
  by the real API (all four listings) and keeps the newest version. Not verified against real
  data: the `pipeline.ref` shape of a package published from CI (the seed publishes packages
  through the API, outside CI); it follows the documented example response.
- The e2e refusal check for `remove artifacts` now passes `--no-keep-latest-per-ref`: it failed
  on every other run of a reused container, depending on whether earlier runs left old artifacts.

## Acceptance criteria

- [x] `gled remove packages --all` lists hidden, processing, pending_destruction and versionless
      packages too.
- [x] The preview shows the ref of each candidate and a `by ref` breakdown.
- [x] `--ref GLOB` and `--ref '!GLOB'` filter packages and artifacts.
- [x] `scripts/check.sh` passes.
