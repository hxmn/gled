# Plan 0010: M8 — Remove stale artifacts and packages

- Status: Done
- Milestone: M8 (plan 0001)
- Target version: 0.9.0
- Related ADRs: ADR-0009

## Goal

Two commands clean up old CI/CD artifacts and package versions:
- `gled remove artifacts --older-than 7d`
- `gled remove packages --older-than 7d8h`

Both re-list candidates from the live server, show a preview (count, size, breakdown), ask once,
then delete. In group and instance roots they work across all child projects with one combined
preview.

## Key decisions

Covered by ADR-0009. Implementation details picked here:

- **Artifact candidates.**
  - gled walks every job of the project with `GET /projects/:id/jobs` (keyset, `id desc`). That is
    the only live listing, and it has no time filter.
  - A job is a candidate when it has non-`trace` artifact files and its `finished_at` (else
    `created_at`) is before `now − older-than`.
  - The size is the sum of the non-trace artifact files. Job logs are never deleted.
  - By default, jobs of the latest **successful** pipeline per ref are kept; the pipeline comes from
    `job.pipeline`. `--no-keep-latest-per-ref` disables this.
  - `--ref GLOB` and `--job GLOB` filter by ref and job name.
- **Artifact deletion.** `DELETE /projects/:id/jobs/:job_id/artifacts` per job, in parallel up to
  the client's concurrency limit. A 403 (locked or protected) is reported as skipped; any other
  error is a failure (exit 4). Afterwards the local DB loses the deleted jobs' non-trace
  `job_artifacts` rows and `jobs.artifacts_size` is recomputed. Downloaded blobs are kept: they are
  the user's copies.
- **Package candidates.**
  - `GET /projects/:id/packages` (all pages; `--type` passes `package_type`) gives the versions.
    `--name GLOB` filters locally.
  - Versions are grouped by `(package_type, name)` and sorted newest first by `created_at`. The
    newest `--keep-latest N` (default 1) are kept, and the rest older than the cutoff are
    candidates.
  - Sizes come from `GET …/packages/:id/package_files` for each candidate.
- **Package deletion.** `DELETE /projects/:id/packages/:id`. A 403 is reported as skipped. Deleted
  packages are removed from the local DB.
- **Durations.** `--older-than` uses the duration parser shared with config: `7d`, `7d8h`, `2w`,
  `36h`. A value of zero is rejected.
- **Confirmation.** As for push:
  - The preview is printed (or `--json`), and `--dry-run` stops there.
  - On a TTY, `remove` asks for confirmation.
  - Without a TTY and without `--yes`, it exits 3.
  - `--yes` alone is enough, because deletion is what the command is for.
- **Oplog.** One row per deletion (command `remove`).
- **E2E runner.**
  - `scripts/e2e-gitlab.sh runner` creates an instance runner (`POST /user/runners`).
  - It starts `gitlab/gitlab-runner` (shell executor) sharing the GitLab container's network
    namespace, so `localhost:8929` resolves, and registers it.
  - With it, the seeded pipelines really run and produce artifacts.

## Design

- `src/remove/mod.rs`: `ArtifactCandidate`, `PackageCandidate`, `select_artifacts(jobs, opts)` and
  `select_packages(pkgs, opts)` (pure functions), `delete_*` (async), and the local DB updates.
- `src/api/endpoints/write.rs`: `project_jobs()`, `delete_job_artifacts()`, `delete_package()`.
- `src/cli/remove.rs`: `gled remove artifacts|packages`, preview rendering and confirmation.
- `output::human_size()`.

## Tests

- Unit tests:
  - Artifact selection: age cutoff, trace-only jobs excluded, latest successful pipeline per ref
    kept (and with the flag off), ref and job globs, `created_at` used when `finished_at` is null.
  - Package selection: keep-latest per name and type, cutoff, name glob, `keep-latest 0`.
- Integration tests (wiremock):
  - The preview JSON, exact DELETE requests after `--yes`, refusal without a TTY, `--dry-run`
    making no writes, a 403 reported as skipped.
  - Packages: keep-latest and the DELETE requests.
  - The local DB is updated afterwards.
- E2E: run the seeded pipelines with the runner, then `remove artifacts --older-than 1s
  --no-keep-latest-per-ref --yes` deletes them; the server confirms. Create two generic package
  versions, then `remove packages --older-than 1s --keep-latest 1 --yes` deletes the older one.

## Acceptance criteria

- [x] `scripts/check.sh` and the e2e suite pass.
- [x] Nothing is deleted without confirmation, `--yes`, or outside `--dry-run`.
- [x] Version 0.9.0, with a changelog entry, the AGENTS template and README updated.
