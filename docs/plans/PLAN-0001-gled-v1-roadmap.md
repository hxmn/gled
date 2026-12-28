# PLAN-0001: gled v1 roadmap

- Status: Implemented (M0–M11 done, v0.12.0, 2026-10-22); 1.0.0 is the owner's call
- Owner: hxmn
- Binding decisions: [ADR-0002 … ADR-0013](../adrs/README.md)
- API reference: [docs/specs/SPEC-0001-gitlab-api.md](../specs/SPEC-0001-gitlab-api.md)

## 1. Goal

gled is a GitLab EDitor: a Rust CLI that mirrors a GitLab project (or a whole group or instance)
into a local workspace for offline analysis. It renders MRs, issues, wiki pages, labels and
milestones as editable files, pushes local edits back safely, and adds glab-like actions plus
analysis reports on top.

Core loop: `gled init` → `gled pull` → edit files → `gled status` / `gled diff` → `gled push` →
`gled pull` …

## 2. Interpretations and assumptions

- "vmed" in the requirements is a typo for **gled**.
- "Active MRs" means `opened` MRs, drafts included. "Closed" means merged and closed MRs
  (`mrs/closed/`). Issues use `open/` and `closed/`.
- "All data available" means the fetch scope in ADR-0006. Heavy content (source, diffs, job logs,
  artifact and package files) is never fetched unless a `fetch.*` flag says so.
- `gled --agents` writes **only** `AGENTS.md` into the current directory. Re-running it updates
  only the section between `<!-- gled:agents:start -->` and `<!-- gled:agents:end -->`. Anything
  outside the markers is never touched. If the file exists but has no markers, the section is
  appended.
- `--version`, `--changelog`, `--full-changelog`, `--agents` and `--help` are top-level flags. The
  first four are mutually exclusive and conflict with subcommands.
- Only subcommands that work are registered, so `gled --help` always matches reality.

## 3. Architecture

### 3.1 Crate layout

There is a single package `gled` with a library and a binary. Integration tests use the library.
It can be split into a workspace later if compile times hurt.

```
src/
  main.rs        # parse CLI, set up tracing and the tokio runtime, dispatch, map errors to exit codes
  lib.rs
  cli/           # clap definitions (one file per command), global options, dispatch
  meta/          # embedded CHANGELOG parsing, AGENTS.md template writer, version info
  workspace/     # discovery (walk up), kinds, layout paths, ancestor chain, recursion helpers
  config/        # key registry (name, type, default, scope, docs), resolution chain, global file
  auth/          # CredentialStore trait: db | keyring | hosts-file, env override, inheritance, glab import
  api/           # HTTP client, pagination, retry/rate limit, errors, endpoints/<area>.rs, models/<area>.rs
  store/         # SQLite open/pragmas, migrations/NNNN_*.sql, per-entity repositories, SQL views
  sync/          # pull engine: per-resource fetchers, watermarks, reconcile, CI window, blobs
  doc/           # document models, YAML front matter, markers, render, parse, three-way merge
  status/        # local/remote change detection, diff summaries
  push/          # change sets → operations, validation, plan, executor, oplog
  remove/        # artifact and package cleanup
  report/        # sql runner, reports (mr-flow, issues, ci, storage)
  git/           # repo.path integration (shells out to git)
  output/        # human tables, --json, colour, progress bars
  ui/            # prompts (inquire wrappers), confirmation, TTY detection
templates/AGENTS.md.tmpl   # content written by `gled --agents`
tests/                     # integration tests (assert_cmd + wiremock), fixtures/gitlab/<area>/*.json
tests/e2e.rs               # #[ignore] e2e tests, need GLED_E2E=1
scripts/e2e-gitlab.sh      # up | seed | capture | down for the GitLab CE 18.x container
```

**Async boundary.**
- Network code (`api`, `sync`, `push`, `remove`) is async on tokio.
- `rusqlite` is synchronous. DB work runs in `spawn_blocking`, with one writer connection per
  workspace behind a mutex and separate read connections (WAL).
- Library modules use `thiserror`, and the CLI boundary uses `anyhow`.
- Library code never prints. All output goes through `output`.

### 3.2 Data flow

```mermaid
flowchart LR
  GL[(GitLab REST v4)] -- pull: fetch --> SY[sync engine]
  SY -- upsert raw+columns --> DB[(.gled/gled.db)]
  DB -- remote model --> MG{3-way merge}
  F[workspace files] -- local model --> MG
  DB -- base model --> MG
  MG -- render --> F
  MG -- new base --> DB
  F -- push: parse+diff vs base --> PL[push plan]
  PL -- confirm --> EX[executor] --> GL
  EX -- refetch + new base --> DB
  DB --> RP[sql / reports / list/view]
```

### 3.3 CLI surface (v1)

```
gled --version | --changelog | --full-changelog | --agents | --help
gled [-C <dir>] [--json] [-v…|-q] [--no-input] [--color auto|always|never] <command>

init        [--url URL] [--token-stdin | --token-env VAR] [--store db|keyring|hosts-file]
            [--project PATH|ID | --group PATH | --instance] [--search TEXT]
            [--include GLOB]… [--exclude GLOB]… [--include-archived] [--all-visible] [--no-pull]
auth        status | login [--token-stdin] [--store …] | logout
doctor      # connectivity, TLS, version gate, token scopes and expiry, keyring, workspace integrity
pull        [--full] [--only mrs,issues,wiki,ci,repo,packages,…] [--jobs N]
status      [--offline] [--exit-code]
diff        [PATH…]
restore     PATH…
push        [PATH…] [--dry-run] [--yes] [--allow-merge] [--allow-delete]
config      list [--all] | get KEY | set KEY VALUE [--global] | unset KEY [--global]
remove      artifacts --older-than D [--ref GLOB] [--job GLOB] [--no-keep-latest-per-ref] [--dry-run] [--yes]
            packages  --older-than D [--type T] [--name GLOB] [--keep-latest N] [--dry-run] [--yes]
sql         [QUERY] [--format table|csv|json] [--schema]
report      mr-flow | issues | ci | storage   [--since D] [--format table|csv|json]
mr          list | view IID | new | create | checkout IID | approve IID | unapprove IID
            | merge IID | rebase IID | comment IID -m TEXT | close IID | reopen IID
issue       list | view IID | new | comment IID -m TEXT | close IID | reopen IID
pipeline    list | view ID
ci          run [--ref R] [--var K=V]… | retry ID [--job] | cancel ID [--job]
job         log ID [--follow]
completions SHELL
```

**Exit codes**

| Code | Meaning |
|------|---------|
| 0 | OK |
| 1 | Error |
| 2 | Usage error (clap) |
| 3 | Confirmation required (no TTY and no `--yes`) |
| 4 | Partial failure (some documents or projects failed) |
| 5 | Blocked by conflicts or invalid files |

### 3.4 Config keys (initial registry)

**Resolution order**, highest first:

1. CLI flag
2. `GLED_<KEY>` env var (`fetch.pipelines.since` becomes `GLED_FETCH_PIPELINES_SINCE`)
3. the current workspace
4. ancestor workspaces
5. global `$XDG_CONFIG_HOME/gled/config.toml`
6. the built-in default

| Key | Type | Default | Purpose |
|-----|------|---------|---------|
| `repo.path` | path | unset | Local source checkout, used for git integration (M10) |
| `fetch.artifacts` | bool | `false` | Download artifact archives into `.gled/blobs/` |
| `fetch.packages` | bool | `false` | Download package files into `.gled/blobs/` |
| `fetch.max_blob_size` | size | `100MiB` | Skip larger blobs, with a warning |
| `fetch.pipelines.since` | duration \| `all` | `90d` | CI history window |
| `fetch.ci_variable_values` | bool | `false` | Also store variable values. Warns when turned on |
| `fetch.users` | `members` \| `all` | `members` | `all` needs an admin token in an instance workspace |
| `fetch.approvals` | bool | `true` | MR approvals, one request per changed MR |
| `fetch.resource_events` | bool | `false` | Label, state and milestone events for richer flow reports |
| `sync.reconcile_every` | duration | `7d` | Full id reconcile to detect deletions |
| `render.system_notes` | bool | `false` | Render system notes in files |
| `api.concurrency` | int | `8` | Requests in flight per host |
| `api.timeout` | duration | `30s` | Per-request timeout |
| `tls.ca_file` | path | unset | Extra PEM roots, merged with the system store |
| `tls.insecure` | bool | `false` | Turn off TLS verification (loud warning) |
| `pull.jobs` | int | `4` | Parallel projects in group or instance workspaces |
| `push.quick_actions` | `warn` \| `block` \| `allow` | `warn` | Handling of `/command` lines in pushed text |

Later milestones may add keys. They must be added to the registry and to `docs/config.md`, which
a test generates and checks.

### 3.5 Database (schema v1 outline; details in the M1/M4 plans)

- **Workspace and system:** `meta`, `instance`, `instance_features`, `credentials`, `config`,
  `sync_state`, `docs` (doc index and base models), `oplog`, `blobs`.
- **Project data:**
  - `project`, `users`, `members`, `labels`, `milestones`
  - `merge_requests`, `mr_labels`, `mr_assignees`, `mr_reviewers`, `mr_approvals`
  - `issues`, `issue_labels`, `issue_assignees`, `discussions`, `notes`, `resource_events`
  - `wiki_pages`, `branches`, `tags`, `protected_refs`, `releases`
  - `pipelines`, `jobs`, `job_artifacts`, `pipeline_schedules`, `environments`, `deployments`
  - `ci_variables`, `packages`, `package_files`
- **Group and instance data:** `group`, `groups`, `projects_index`, `epics`, group `labels` and
  `milestones`, `members`.
- **Analysis views (stable contract):** `v_merge_requests`, `v_mr_flow`, `v_issues`, `v_pipelines`,
  `v_jobs`, `v_artifacts`, `v_packages`, `v_notes`. They are documented in `docs/schema.md`.

## 4. Milestones

Each milestone is one or more tasks, and each task follows the workflow in `AGENTS.md`: a detailed
plan (`docs/plans/NNNN-…`) → ask the owner about any key decision that has no ADR → implement →
run fmt, clippy and tests → bump the version and changelog → update the `--agents` template, README
and docs → one local commit on `main` per milestone (never pushed) → tick the tracker in §6.

The version shown for each milestone is the target. Before 1.0, minor bumps mark features (ADR-0010).

### M0: Bootstrap and meta flags (0.1.0)

**Scope**
- `Cargo.toml` (edition 2024, `rust-version`, `license = "MIT OR Apache-2.0"`), the license files,
  README skeleton, `CHANGELOG.md` with 0.1.0, `.gitignore`, `rustfmt.toml`, `deny.toml`.
- CLI skeleton:
  - global options
  - `--version` (clap), `--changelog`, `--full-changelog`, `--agents`, `--help`
  - `completions`
- `meta::changelog`: parse Keep a Changelog sections and strip link references. Guard test: a
  section exists for `CARGO_PKG_VERSION` and `[Unreleased]` is empty.
- `meta::agents`: write and update AGENTS.md from `templates/AGENTS.md.tmpl` between markers, and
  never clobber outside them.
- Error type and exit-code mapping, tracing setup (`-v`, `GLED_LOG`), output basics (`--json`,
  `NO_COLOR`).
- `.github/workflows/ci.yml` (fmt, clippy, test on Linux and macOS, cargo-deny) and
  `.github/workflows/release.yml` (auto-tag `vX.Y.Z` when the version changes on main, build the 4
  targets, release notes from `gled --changelog`).

**Acceptance**
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` are green.
- `gled --version` prints `gled 0.1.0`. `--changelog` prints the 0.1.0 section.
  `--full-changelog` prints everything.
- `gled --agents` is idempotent and preserves user content (snapshot tests).
- The workflow YAML is valid (`actionlint` if available).

### M1: Workspace, store, config (0.2.0)

**Scope**
- Workspace discovery: walk up from the current directory, `-C`, three kinds, ancestor chain.
- `.gled/` creation with modes 0700 and 0600 and `.gled/.gitignore`.
- Store:
  - open with WAL and foreign keys
  - migration framework (`rusqlite_migration`) and the newer-schema guard
  - core tables `meta`, `credentials`, `config`, `sync_state`, `docs`, `oplog`
- Config:
  - typed key registry with validation (bool, int, duration, size, enum, path)
  - the resolution chain (§3.4) and the global TOML file
  - `gled config list/get/set/unset [--global]`
  - generated `docs/config.md`, with a test that it is up to date

**Acceptance**
- Unit and integration tests cover discovery from nested subdirectories, every level of config
  precedence, rejection of invalid values, and migration on an existing DB.

### M2: Credentials and API foundation (0.3.0)

**Scope**
- Auth:
  - the `CredentialStore` trait and the db, keyring and hosts-file backends
  - the env-var order and `inherit` (ADR-0003)
  - keyring availability detection
  - glab config import (read-only)
  - token redaction in logs and errors
- API client (ADR-0005):
  - builder: TLS, CA merge, insecure mode, proxy, timeouts, User-Agent
  - offset and keyset paginators (Link / `x-next-page`, never `x-total`)
  - backon retries honouring `Retry-After` and `RateLimit-*`
  - per-host semaphore
  - typed errors with hints
- Calls: `/metadata` with the ≥18.0 gate (ADR-0004), `/user`, `/personal_access_tokens/self`
  (scopes, `granular_scopes`, expiry warning).
- Commands: `gled auth status|login|logout`.
- E2E harness: `scripts/e2e-gitlab.sh up|seed|capture|down` boots `gitlab/gitlab-ce:18.x` and
  creates an admin PAT. First fixtures captured.

**Acceptance**
- wiremock tests: multi-page offset, keyset `Link` traversal, 429 + `Retry-After`, 5xx retry, no
  retry after a non-idempotent request was sent, 401/403 mapping, version gate.
- The credential precedence matrix is covered.
- `GLED_E2E=1` connects to the container.

### M3: `gled init` and `gled doctor` (0.4.0)

**Scope**
- Interactive init (inquire):
  1. URL
  2. token (masked, or imported from glab)
  3. storage backend (default db)
  4. validate the token and scopes
  5. choose the target: a project (by path or id, from a fuzzy membership list, or by substring
     search), a group, or the instance
  6. confirm
- Non-interactive init: every prompt has a flag. `--no-input` fails on any missing value.
- Recursive init:
  - `--group`: subgroups and projects (`with_shared=false`), `--include`/`--exclude` globs,
    archived projects excluded by default
  - `--instance`: membership projects by default, `--all-visible` for self-managed admins
  - creates the root workspace and the child project workspaces (credentials `inherit`), with
    namespace-mirroring directories
- Refuse to init inside an existing workspace of the same entity. Allow nesting under a group or
  instance root.
- `gled doctor`: connectivity, DNS/TLS diagnostics (with CA hints), version gate, token
  scopes/expiry, keyring availability, workspace integrity.
- In M3, init ends by running a metadata-only sync. M4 switches it to a full `pull`.

**Acceptance**
- Integration tests for project, group and instance init (wiremock), including include/exclude and
  archived handling.
- E2E init of the seeded group.
- `doctor` output snapshot.

### M4: Pull engine (0.5.0)

**Scope**
- Migrations for all entity tables (§3.5).
- Endpoint modules: members, labels, milestones (project and ancestors), branches, tags, protected
  refs, releases, MRs (+ discussions, approvals), issues (+ discussions), wiki (`with_content`),
  pipelines (+ child pipelines via `source=parent_pipeline`), jobs (`include_retried=true`),
  trigger jobs (`trigger_jobs` on 19.2+, `bridges` before), environments, deployments, schedules,
  variables (values only with the opt-in), packages and package files, group epics (EE-detected),
  resource events (opt-in).
- Incremental sync:
  - watermarks with a 5-minute overlap, advanced only on success
  - the CI window
  - periodic reconcile for deletions (`deleted_at`), and `--full`
  - the `user_notes_count` fallback
- Blob downloads when the `fetch.*` flags are on, with the size cap and redirects followed.
- Progress bars, tolerance of partial failure (exit 4), resumability.
- Recursive pull: `pull.jobs` projects in parallel with a shared host semaphore. A group-root pull
  finds new or removed projects.
- `init` now runs a full pull unless `--no-pull` is given.

**Acceptance**
- wiremock tests for the initial sync, an incremental sync (asserting the `updated_after` query and
  that only changed parents' discussions are refetched), reconcile, and blob caps.
- E2E pull of the seeded project. It confirms whether a new note bumps the parent's `updated_at`,
  and the answer goes into `docs/specs/SPEC-0001-gitlab-api.md`.
- Initial-sync request counts are logged so later performance work has a baseline.

### M5: Documents, render and parse (0.6.0)

**Scope**
- `docs/format.md` (the full spec of ADR-0007).
- Document models (MR, issue, wiki page, labels.yaml, milestones.yaml). The YAML goes through a
  `doc::yaml` wrapper so the crate can be swapped.
- Rendering and parsing, with errors that point to the line, marker escaping, and the draft-prefix
  mapping.
- File materialization on pull, using the doc index (base model and hash).
- Files move between state folders. Unmodified files are re-rendered. In M5, modified files are
  left alone and reported; M6 adds merging.
- `mr new` / `issue new` scaffold files in `new/`.

**Acceptance**
- proptest round-trips.
- insta snapshots of the rendered fixture project tree.
- Parse-error tests (bad YAML, unknown key, broken marker, edited `meta`).

### M6: Status, diff, restore, merge on pull (0.7.0)

**Scope**
- Change detection: hash → parse → field diff against the base.
- `status`: local changes, conflicts, invalid files, the remote check (`--offline`,
  `--exit-code`). Group roots aggregate.
- `diff` and `restore`.
- Three-way merge on pull per ADR-0008: scalar and set rules, diffy text merge with Git markers, a
  `conflicts:` block, backups, keeping pending additions.

**Acceptance**
- A table-driven merge test suite covering every field kind and every
  base/local/remote combination.
- Snapshots of status and diff.
- An integration test: edit locally → the remote changes → pull → the merged file matches its
  snapshot.

### M7: Push (0.8.0)

**Scope**
- Change sets → operations, with validation:
  - usernames → ids
  - milestone titles → global ids
  - unknown labels → a warning
  - CE single-assignee rule
  - quick-action lines (`push.quick_actions`)
- Plan rendering and confirmation per ADR-0009 (`--dry-run`, `--yes`, `--allow-merge`,
  `--allow-delete`, refusal without a TTY).
- Freshness check against the base.
- Executor:
  - field PUT using `add_labels`/`remove_labels`, draft prefix, `state_event`
  - new comments, replies, edits of the token user's own notes, resolve and unresolve
  - merge with the `sha` guard
- Create from `new/` files (MRs and issues). Wiki create, update and delete. labels.yaml and
  milestones.yaml CRUD.
- Refetch, set the new base, re-render. Write to `oplog`. Partial failures exit with 4.

**Acceptance**
- wiremock tests assert the exact method, path and body for every operation type.
- Tests for refusing without a TTY, the freshness-conflict skip, and resuming after a partial
  failure.
- E2E edit → push → pull cycle on the container, including a merge.

### M8: Remove (0.9.0)

**Scope**
- `remove artifacts` and `remove packages` per ADR-0009: live candidate listing, keep the latest
  successful pipeline's artifacts per ref, `--keep-latest N` (default 1), filters, preview table
  (count, size, breakdown), confirmation.
- Combined runs across a group or instance root.
- The local DB is updated after deletion.

**Acceptance**
- Tests for the selection logic (edge cases: retried jobs, refs with no successful pipeline, locked
  artifacts, 403-protected packages), `--dry-run`, and refusal without a TTY.
- E2E deletion of seeded artifacts and packages.

### M9: Analysis (0.10.0)

**Scope**
- `gled sql`: read-only connection (`query_only`), table/csv/json output, `--schema`.
- The analysis views and `docs/schema.md`.
- Reports:
  - `mr-flow`: time to first review (first non-author, non-system note or approval), time to
    merge, stale MRs, reviewer load, throughput per milestone
  - `issues`: age, open/close trend, per label and milestone
  - `ci`: duration trend (median and p90 per week), failure rate per job, flaky jobs (same SHA and
    job name, failed then succeeded), slowest stages, queue time
  - `storage`: artifact and package bytes by age, job, ref and type, and what `--older-than`
    would free
- Group-root aggregation: iterate the child DBs and add a `project` column.

**Acceptance**
- A fixture DB with hand-computed expected numbers, checked with insta snapshots for each report and
  format.

### M10: glab-like commands (0.11.0)

**Scope**
- Local `mr|issue|pipeline list/view` with filters and `--json`.
- MR actions: approve (`sha`), unapprove, merge (confirmation per ADR-0009), rebase, comment,
  close, reopen.
- CI actions: `ci run|retry|cancel`, and `job log --follow` (polls the trace endpoint and never
  stores the log).
- `repo.path` integration (shells out to git):
  - `mr create` from the current branch, offering `git push -u` if the branch isn't on the remote
  - `mr checkout IID`
  - links local branches to MRs, shown in `mr list` and `status`
- After every action, the affected entity is refetched and re-rendered.

**Acceptance**
- wiremock tests for each action.
- Git integration tests with temporary repos and a bare remote.

### M11: Hardening and v1 readiness (0.12.0)

**Scope**
- Final AGENTS.md template: a complete command reference, a safe testing recipe (the throwaway
  container, `--dry-run`, `--json`), and the file-format cheat sheet.
- README user guide.
- A performance pass on a large seeded project (request counts, adaptive throttling from
  `RateLimit-Remaining`).
- Review of every error message for clarity.
- Verify the release workflow end-to-end on a real tag.
- The owner decides whether this becomes 1.0.0.

**Acceptance**
- The full e2e scenario suite is green.
- `gled doctor` is clean on the container.
- Release artifacts install and run on Linux and macOS.

## 5. Risks and mitigations

| Risk | Mitigation |
|------|------------|
| GitLab.com rate limits (and the proposed hourly plan limits) make the first sync of a big project slow | Low default concurrency, adaptive throttling, resumable watermarks, `fetch.*` toggles, `--only` |
| Undocumented `updated_at` behaviour for new notes | Verified in e2e in M4. The `user_notes_count` fallback |
| Work-item-only fields (status, custom fields) aren't visible over REST | Out of scope for v1, documented. A GraphQL ADR later if needed |
| `serde-saphyr` is young and its API differs from serde_yaml | Isolated behind `doc::yaml`. Round-trip property tests |
| The three-way merge has edge cases | Table-driven tests, backups before every rewrite, `restore` |
| Quick actions in pushed text cause side effects | Plan warnings, the `push.quick_actions` policy |
| Token leaks through the DB file | 0600 mode, `.gled/.gitignore`, redaction, optional keyring or hosts-file |
| The Docker e2e needs heavy resources | Opt-in, the container is reused, and the default suite is fully mocked |
| No `If-Match` on the server | A freshness check right before writing. Merges use the `sha` guard. A small race window is accepted |

## 6. Progress tracker

- [x] M0: Bootstrap and meta flags (0.1.0)
- [x] M1: Workspace, store, config (0.2.0)
- [x] M2: Credentials and API foundation (0.3.0)
- [x] M3: `gled init` and `gled doctor` (0.4.0)
- [x] M4: Pull engine (0.5.0)
- [x] M5: Documents, render and parse (0.6.0)
- [x] M6: Status, diff, restore, merge on pull (0.7.0)
- [x] M7: Push (0.8.0)
- [x] M8: Remove (0.9.0)
- [x] M9: Analysis (0.10.0)
- [x] M10: glab-like commands (0.11.0)
- [x] M11: Hardening and v1 readiness (0.12.0)

## 7. Deferred (not in v1; each needs its own plan and ADR)

- `gled remove images --older-than`: the container registry bulk tag delete supports `older_than`
  natively.
- Group wikis (Premium), editing epics or work items (GraphQL), issue status and custom fields.
- Starting new diff (line) comments from files.
- Windows support.
- Cross-project SQL in one query (ATTACH-based) beyond the per-project aggregation.
