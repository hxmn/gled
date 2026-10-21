# ADR-0006: Local data model and fetch scope

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

The workspace DB must support offline analysis (with SQL), act as the base for three-way merges, and
survive GitLab API changes. Fetching must cover "all data available", but skip heavy content and
avoid storing secrets by default.

## Decision

**Engine.**
- SQLite via `rusqlite` with the `bundled` feature, WAL journal mode, foreign keys on.
- Migrations are forward-only, managed by `rusqlite_migration` through `PRAGMA user_version`. A DB
  created by a newer gled is refused by an older one.

**Table shape.**
- Every synced entity table has its key columns (ids, state, timestamps, foreign keys), a `raw` JSON
  column holding the API object exactly as received, and `synced_at`.
- Many-to-many relations get child tables, such as `mr_labels`, `mr_assignees`, `mr_reviewers` and
  `issue_labels`, so SQL stays simple.
- **Stable analysis contract.** The SQL views (`v_*`) are the contract for analysis and are
  documented in `docs/schema.md`. Base tables may change between versions.

**Fetch scope (defaults).**

| Data | Scope |
|------|-------|
| Project, members (including inherited), labels and milestones (project and ancestor groups), branches, protected branches/tags, tags, releases, wiki pages (with content), environments, pipeline schedules | Full refresh on every pull |
| MRs, issues, with their discussions/notes; approvals for MRs | Full history, then incremental by `updated_after` |
| Pipelines, jobs (including retried), bridges, deployments | Window `fetch.pipelines.since` (default `90d`, or `all`), then incremental |
| Artifact metadata (from job JSON) and package/package-file metadata | Always |
| Artifact and package files | Only if `fetch.artifacts` / `fetch.packages` (default `false`). Stored in `.gled/blobs/`, capped by `fetch.max_blob_size` |
| CI/CD variables | Key, type, scope and flags always. Values only if `fetch.ci_variable_values=true` (default `false`); turning it on prints a warning that the DB will hold secrets |
| Users | Members, plus every user embedded in fetched objects (no extra requests). `fetch.users=all` (instance workspace with an admin token) fetches all users |
| Never fetched | Source code, diffs, job logs, container image layers |

**Deletions.**
- Full-refresh entities are replaced each time.
- Incrementally synced entities are reconciled by listing their ids every `sync.reconcile_every`
  (default `7d`) or on `gled pull --full`. Rows missing on the server get `deleted_at` set; they are
  not removed.

**Doc index.**
- The `docs` table has one row per materialized file: path, kind, key (iid or slug), the **base
  model** (the normalized document as of the last sync, as JSON), the hash of the text last written,
  and the remote `updated_at` at that time.
- It is the base for three-way merges (ADR-0008) and for `status`/`push`.

**Sync state.** The `sync_state` table stores a watermark per resource: the highest `updated_at`
seen, and when the last full reconcile ran. A watermark only advances after its resource synced
completely.

## Consequences

- Raw JSON roughly doubles storage, but it makes analysis forward-compatible, and new columns can be
  backfilled by a migration without refetching.
- The doc index makes the DB the single source of truth for the base of every file.

## Alternatives considered

- Fully normalized tables only. Rejected: brittle against API changes.
- JSON only. Rejected: awkward to query.
- Fetching all pipeline history by default. Rejected: too slow on big projects. Available via `all`.
