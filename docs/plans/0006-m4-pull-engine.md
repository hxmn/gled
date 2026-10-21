# Plan 0006: M4 — Pull engine

- Status: Done
- Milestone: M4 (plan 0001)
- Target version: 0.5.0
- Related ADRs: ADR-0005, ADR-0006, ADR-0008, ADR-0015

## Goal

`gled pull` fills the workspace database with everything ADR-0006 lists: members, users, labels,
milestones, repository refs, releases, wiki, MRs and issues with their discussions, approvals,
pipelines, jobs, artifact metadata, environments, deployments, schedules, CI variables, and
packages. After the first sync it is incremental. In group and instance roots it pulls every child
project in parallel and initializes newly appeared projects. `gled init` runs a pull unless
`--no-pull` is given. Rendering to files comes in M5.

## Key decisions

Covered by ADR-0006, ADR-0008 and ADR-0015. Implementation details picked here:

- **DB access from async code.** A `Db` handle (`Arc<Mutex<Store>>`) runs each closure with
  `spawn_blocking`. No connection is held across `.await`. Writes for one API page are batched in
  a transaction.
- **Resource groups.** Each resource group syncs independently. A failure is recorded and the other
  groups continue. A watermark advances only when its group fully succeeded. The result is exit 4
  (partial) if any group failed.

  | Group | Endpoints | Strategy |
  |---|---|---|
  | `project` | `GET /projects/:id` | refresh |
  | `members` | `/members/all` | full replace, upserts users |
  | `labels` | `/labels?include_ancestor_groups=true` | full replace |
  | `milestones` | `/milestones?include_ancestors=true` | full replace |
  | `repo` | branches, tags, protected branches and tags, releases | full replace |
  | `wiki` | `/wikis?with_content=1` | full replace; skipped when the wiki is disabled (403/404) |
  | `mrs` | `/merge_requests?state=all&order_by=updated_at&sort=asc[&updated_after=W−5min]` | incremental, then discussions and approvals of the affected MRs (ADR-0015) |
  | `issues` | `/issues?...` | the same pattern, with discussions |
  | `ci` | `/pipelines?order_by=updated_at&sort=asc&updated_after=max(W−5min, now−since)`, plus `source=parent_pipeline` for child pipelines | for each changed pipeline: detail, jobs (`include_retried=true`), trigger jobs (`trigger_jobs` on ≥ 19.2, `bridges` before) |
  | `deployments` | `/deployments?order_by=updated_at&updated_after=…` | windowed like `ci` |
  | `environments`, `schedules` | | full replace |
  | `variables` | `/variables` | full replace; values dropped unless `fetch.ci_variable_values`; a 403 (not a maintainer) is skipped with a note |
  | `packages` | `/packages` and `/packages/:id/package_files` | full replace |
  | `events` | `/events?action=commented&after=<date>` | feeds the `mrs` and `issues` discussion refresh |

- **Child pipelines.** The second listing with `source=parent_pipeline` is required, because the
  default listing excludes child pipelines (verified in the docs).
- **Users.** Upserted from every embedded user object (`author`, `assignees`, `reviewers`,
  `merge_user`, `closed_by`, note authors, pipeline and job `user`) and from members. There are no
  extra requests, except `fetch.users=all` in an instance root (`/users`, keyset).
- **Reconcile.**
  - When `sync.reconcile_every` has elapsed, or with `--full`, MR and issue iids are listed in full
    (`view=simple` for MRs). Rows missing on the server get `deleted_at` set.
  - All discussions are refetched.
  - The watermarks are ignored, so this is a full refetch.
- **Blobs.**
  - `fetch.artifacts` downloads each job's archive (`artifacts_file`) to
    `.gled/blobs/artifacts/<job_id>/<filename>` when the size is within `fetch.max_blob_size`.
  - `fetch.packages` downloads **generic** package files from
    `/packages/generic/:name/:version/:file`. Other package types have registry-specific download
    APIs and are not downloaded in v1 (documented).
  - Files that are already present with a matching size are skipped.
- **`--only`** limits the run to the listed groups (`mrs,issues,ci,…`).
- **Progress.** On a TTY (and not `--json` or `-q`), an indicatif spinner per project shows the
  current group. Otherwise there is no progress output.
- **Summary.** Per project: items per group, requests made, duration and failures. It goes to
  stdout (or `--json`) and to `.gled/logs/last-pull.json`.
- **Group and instance roots.**
  - The group's own data is pulled first: group info, group labels (`only_group_labels`), group
    milestones, members, and epics (EE-detected; 403/404 means unavailable).
  - Then the project index is refreshed with the same filters as `init`. Init now persists them
    in `meta.init_filters`; older roots without filters take every non-archived project.
  - New projects are initialized as children. Projects that disappeared are reported but not
    deleted.
  - Finally `pull.jobs` children run in parallel, sharing one API client and so one concurrency
    limit.
- **Request counting.** The client counts requests (an atomic), for summaries and the performance
  baseline.

## Design

- `src/store/migrations/0003_project_data.sql`: every table in plan 0001 §3.5, plus
  `instance_features` and `blobs`.
- `src/store/data.rs`: upsert and replace helpers per table, `set_deleted`, watermark
  get and set, user upsert.
- `src/api/endpoints/{members,labels,milestones,repo,wiki,mrs,issues,notes,ci,deploy,variables,packages,events}.rs`,
  each with a doc link.
- `src/api/mod.rs`: a `download(req, dest)` streaming helper and the request counter.
- `src/sync/mod.rs`: `Db`, `SyncOptions`, `pull_project(client, ws, opts) -> ProjectReport`, and
  `pull_root(...)` for group and instance roots.
- `src/sync/{project,mrs,issues,ci,misc,blobs,users,root}.rs`.
- `src/cli/pull.rs`: `gled pull [--full] [--only LIST] [--jobs N]`.
- `src/cli/init.rs`: calls the pull at the end, and persists `init_filters`.

## Tests

- Unit tests: the users collector, column extraction from the captured fixtures, watermark
  arithmetic, and window start computation.
- Integration tests (`tests/cli_pull.rs`, wiremock serving the captured fixtures in
  `tests/fixtures/gitlab/web/`):
  - Full pull: row counts match the fixtures; variable values are absent by default; system notes
    are stored; job artifacts are recorded.
  - Second pull: `updated_after` is sent, and only open items, changed items and items with
    comment events get their discussions refetched.
  - `--only mrs` runs only that group.
  - A failing group gives exit 4, and its watermark is not advanced.
  - `fetch.ci_variable_values=true` stores values.
  - `fetch.packages=true` downloads the generic files.
  - A group root pulls its children.
- E2E: a pull of `gled-e2e/web` and of the group root against the container, with counts checked.

## Acceptance criteria

- [x] fmt, clippy, tests and deny are green; the e2e pull passes.
- [x] Incremental behaviour is verified by the requests mocks receive.
- [x] Version 0.5.0, with a changelog entry; README and the AGENTS template are updated.
