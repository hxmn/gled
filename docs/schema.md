# SQL views

<!-- Generated from src/report/schema.rs and migrations; run `GLED_UPDATE_DOCS=1 cargo test schema_docs` to update. -->

`gled sql` runs read-only queries against the workspace database (`.gled/gled.db`). The views below are
the stable contract: columns are only ever added. Base tables (`merge_requests`, `notes`, `jobs`, …) are
internal and may change between versions; every base table also keeps the full GitLab object in a `raw`
JSON column (use `json_extract(raw, '$.field')`).

Timestamps are RFC 3339 text in UTC; use SQLite's `julianday()` / `strftime()` for arithmetic.

```sh
gled sql "SELECT author, count(*) FROM v_merge_requests WHERE state = 'merged' GROUP BY author"
gled sql --format csv "SELECT * FROM v_jobs WHERE status = 'failed'" > failed.csv
gled sql --schema
```

## `v_merge_requests`

Merge requests with author, milestone, labels, assignees, reviewers and hours to merge.

| Column | Type |
|--------|------|
| `iid` | INTEGER |
| `title` | TEXT |
| `state` | TEXT |
| `draft` | INTEGER |
| `author` | TEXT |
| `source_branch` | TEXT |
| `target_branch` | TEXT |
| `milestone` | TEXT |
| `labels` | any |
| `assignees` | any |
| `reviewers` | any |
| `created_at` | TEXT |
| `updated_at` | TEXT |
| `merged_at` | TEXT |
| `closed_at` | TEXT |
| `merged_by` | TEXT |
| `user_notes_count` | INTEGER |
| `detailed_merge_status` | TEXT |
| `hours_to_merge` | any |
| `web_url` | TEXT |

## `v_mr_flow`

Review flow per MR: first review (first non-system comment by someone other than the author), hours to first review and to merge.

| Column | Type |
|--------|------|
| `iid` | INTEGER |
| `state` | TEXT |
| `author` | TEXT |
| `created_at` | TEXT |
| `first_review_at` | any |
| `merged_at` | TEXT |
| `hours_to_first_review` | any |
| `hours_to_merge` | any |
| `comments` | any |
| `reviewers` | any |

## `v_issues`

Issues with author, milestone, labels, assignees and age in days (until closed, or until now).

| Column | Type |
|--------|------|
| `iid` | INTEGER |
| `title` | TEXT |
| `state` | TEXT |
| `issue_type` | TEXT |
| `confidential` | INTEGER |
| `author` | TEXT |
| `milestone` | TEXT |
| `labels` | any |
| `assignees` | any |
| `created_at` | TEXT |
| `updated_at` | TEXT |
| `closed_at` | TEXT |
| `due_date` | TEXT |
| `weight` | INTEGER |
| `user_notes_count` | INTEGER |
| `age_days` | any |
| `web_url` | TEXT |

## `v_notes`

All comments and system notes of MRs and issues, with author.

| Column | Type |
|--------|------|
| `id` | INTEGER |
| `noteable_type` | TEXT |
| `noteable_iid` | INTEGER |
| `discussion_id` | TEXT |
| `author` | TEXT |
| `system` | INTEGER |
| `internal` | INTEGER |
| `resolvable` | INTEGER |
| `resolved` | INTEGER |
| `created_at` | TEXT |
| `updated_at` | TEXT |
| `body` | TEXT |

## `v_pipelines`

Pipelines (within `fetch.pipelines.since`) with job counts and failed (non-allowed) job counts.

| Column | Type |
|--------|------|
| `id` | INTEGER |
| `iid` | INTEGER |
| `ref` | TEXT |
| `sha` | TEXT |
| `status` | TEXT |
| `source` | TEXT |
| `is_child` | INTEGER |
| `user` | TEXT |
| `created_at` | TEXT |
| `started_at` | TEXT |
| `finished_at` | TEXT |
| `duration` | INTEGER |
| `queued_duration` | REAL |
| `jobs` | any |
| `failed_jobs` | any |
| `web_url` | TEXT |

## `v_jobs`

Jobs (including retried ones and trigger jobs) with their pipeline's commit SHA.

| Column | Type |
|--------|------|
| `id` | INTEGER |
| `pipeline_id` | INTEGER |
| `kind` | TEXT |
| `name` | TEXT |
| `stage` | TEXT |
| `status` | TEXT |
| `ref` | TEXT |
| `sha` | TEXT |
| `allow_failure` | INTEGER |
| `retried` | INTEGER |
| `failure_reason` | TEXT |
| `created_at` | TEXT |
| `started_at` | TEXT |
| `finished_at` | TEXT |
| `duration` | REAL |
| `queued_duration` | REAL |
| `user` | TEXT |
| `artifacts_size` | INTEGER |
| `artifacts_expire_at` | TEXT |

## `v_artifacts`

Artifact files of jobs (job logs excluded) with size and age.

| Column | Type |
|--------|------|
| `job_id` | INTEGER |
| `job` | TEXT |
| `ref` | TEXT |
| `pipeline_id` | INTEGER |
| `file_type` | TEXT |
| `filename` | TEXT |
| `size` | INTEGER |
| `created_at` | any |
| `expire_at` | TEXT |
| `age_days` | any |

## `v_packages`

Package versions with total size, file count and age.

| Column | Type |
|--------|------|
| `id` | INTEGER |
| `name` | TEXT |
| `version` | TEXT |
| `package_type` | TEXT |
| `status` | TEXT |
| `created_at` | TEXT |
| `size` | INTEGER |
| `files` | any |
| `age_days` | any |
