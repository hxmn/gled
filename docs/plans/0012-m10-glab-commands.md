# Plan 0012: M10 — glab-like commands

- Status: Done
- Milestone: M10 (plan 0001)
- Target version: 0.11.0
- Related ADRs: ADR-0009, ADR-0013

## Goal

Everyday GitLab operations without editing files:

- local `list` and `view` of MRs, issues and pipelines (offline, from the DB)
- MR actions: approve, unapprove, merge, rebase, comment, close, reopen
- issue actions: comment, close, reopen
- CI actions: run, retry, cancel
- live job logs
- git integration through `repo.path`: `mr create` from the current branch, `mr checkout`, and
  local-branch markers in `mr list`

## Key decisions

Covered by ADR-0009 and ADR-0013 (shell out to `git`). Implementation details picked here:

- **Confirmation (ADR-0009, "all server-changing commands").**
  - Every action prints a one-line summary of what it will do and asks on a TTY.
  - `--yes` skips the question. Without a TTY and without `--yes`, the command exits 3.
  - `mr merge` is the only action marked dangerous (`!!`). For an explicit `gled mr merge`,
    `--yes` is enough, because the command itself is the request.
- **After every action**, the affected MR, issue or pipeline is re-fetched into the DB and the
  files are re-materialized. Local edits are merged, not clobbered (M6).
- **`mr merge`.**
  - The `sha` guard comes from the DB's head SHA; `--sha` overrides it.
  - `--squash` and `--remove-source-branch` are available.
  - `--auto` sets `auto_merge: true` (merge when the pipeline succeeds; GitLab 18+).
- **`job log ID [--follow]`.**
  - `GET /projects/:id/jobs/:id/trace` returns plain text and is never stored.
  - `--follow` polls the trace every 2 s and prints only the new bytes until the job reaches a
    finished state.
  - A new `Client::get_text` helper returns raw bytes as UTF-8, replacing invalid sequences.
- **`ci run [--ref R] [--var K=V]…`.**
  - `POST /projects/:id/pipeline` with `variables`. The default ref is the project's default branch.
  - `retry` and `cancel` take a pipeline id, or a job id with `--job`.
- **List filters.**
  - `mr list`: `--state opened|closed|merged|all` (default `opened`), `--author`, `--reviewer`,
    `--label`, `--limit` (default 50).
  - `issue list`: the same filters, without `--reviewer`.
  - `pipeline list`: `--ref`, `--status`, `--limit`.
  - All of them support `--json`.
- **Git** (`repo.path` must be set; gled checks with `git -C <path> rev-parse`):
  - `mr create [--title T] [--target B] [--draft] [--push]` takes the current branch as the source
    and defaults the title to the last commit subject.
    - When the branch does not exist on GitLab, `--push` runs `git push -u origin <branch>`;
      otherwise the command fails with a hint.
    - The MR is then created (after confirmation) and pulled into the workspace.
  - `mr checkout IID`:
    - For a same-project MR: check out the local branch if it exists; otherwise
      `git fetch origin <branch>` and `git checkout -b <branch> --track origin/<branch>`.
    - For a fork MR: fetch `refs/merge-requests/<iid>/head` into `mr/<iid>` and check it out.
    - gled never resets an existing local branch.
  - In `mr list`, a `local` column shows `yes` when the source branch exists in the local repo.

## Design

- `src/api/endpoints/actions.rs`: approve, unapprove, merge, rebase, branch_get,
  pipeline_create, pipeline_retry, pipeline_cancel, job_retry, job_cancel, job_get, job_trace.
- `src/api/mod.rs`: `get_text()`.
- `src/actions.rs`: `refresh_item(client, store, ws, kind, iid)`, which reuses the push refresh
  logic (moved to a shared `pub` function), then materializes.
- `src/git.rs`: `Repo { path }` with `current_branch`, `last_subject`, `local_branches`, `fetch`,
  `checkout`, `checkout_track`, `push_upstream`, and a `run` helper that reports stderr.
- `src/cli/mr.rs`, `src/cli/issue.rs`: new subcommands. `src/cli/pipeline.rs`, `src/cli/ci.rs`,
  `src/cli/job.rs`: new.

## Tests

- Unit tests: `git.rs` against a temporary repo (current branch, local branches, subject); the
  `--var K=V` parser.
- Integration tests (wiremock):
  - `mr list` filters and the JSON shape, `mr view`.
  - approve (with the SHA), merge (`--yes`, refusal without a TTY), comment, close and reopen send
    the right requests and refresh the file.
  - `ci run` sends `ref` and `variables`; retry and cancel hit the right paths.
  - `job log` prints the trace, and `--follow` stops when the job finishes (the mock serves
    growing traces).
  - `mr checkout` and `mr create --push` against a temporary local repo with a bare remote
    (create-MR request asserted).
- E2E: approve, comment, close and reopen on MR 1; `ci run` then `job log --follow` with the
  runner; `mr checkout` in a real clone.

## Acceptance criteria

- [x] `scripts/check.sh` and the e2e suite pass.
- [x] Actions follow ADR-0009 confirmation rules.
- [x] Version 0.11.0, with a changelog entry, AGENTS template and README updated.
