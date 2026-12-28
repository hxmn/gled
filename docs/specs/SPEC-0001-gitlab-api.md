# GitLab REST API notes for gled

These notes are a map, not the spec. They were compiled on 2026-10-21 from the official doc sources
(the `gitlab-org/gitlab` master branch, around 19.6), and docs.gitlab.com always wins over them.
Before implementing an endpoint, **read its official page** and link it in the endpoint function's
doc comment (ADR-0005). Fix this file when the docs disagree with it.

## Auth & identity

- **Header:** `PRIVATE-TOKEN: <t>` is the recommended form; `Authorization: Bearer <t>` also works. **gled uses Bearer** (ADR-0014): reqwest strips it on cross-host redirects, so the token never reaches a CDN.
  <https://docs.gitlab.com/api/rest/authentication/>
- **401 / 403:** 401 means the token is missing or invalid. 403 `insufficient_scope` means a scope
  is missing; the body and the `WWW-Authenticate` header list the scopes that would work.
- **Scopes:**
  - `read_api` is GET/HEAD only. `api` is read and write.
  - Fine-grained PATs became GA in 19.2. They carry `granular_scopes` and may have an empty `scopes`
    list. <https://docs.gitlab.com/security/tokens/access_token_scopes/>
- **Current user:** `GET /user`.
- **Token info:** `GET /personal_access_tokens/self` returns `scopes`, `expires_at`, `active`,
  `revoked`, `last_used_at`. <https://docs.gitlab.com/api/personal_access_tokens/>
- **Version and edition:** `GET /metadata` (same as `/version`) returns `version`, `revision`,
  `enterprise` and `kas`. <https://docs.gitlab.com/api/metadata/>

## Pagination & rate limits

<https://docs.gitlab.com/api/rest/#pagination>

**Offset pagination**
- Params: `page`, `per_page` (max 100).
- Headers: `x-next-page`, `Link`, `x-total`. `x-total`, `x-total-pages` and `rel="last"` are
  **omitted above 10k results**.
- Max offset is 50k. It applies only on endpoints that also support keyset.

**Keyset pagination**
- `pagination=keyset&order_by=…&sort=…`. Follow `Link rel="next"`.
- gled uses it for:
  - projects (`id`)
  - project jobs (`id` desc only)
  - project issues (18.3+)
  - users
  - registry tags (gitlab.com only)
- **MRs, notes, discussions and pipelines are offset only.**

**GitLab.com rate limits** (<https://docs.gitlab.com/user/gitlab_com/rate_limits/>)
- Authenticated API: 2,000/min per user. All traffic: 2,000/min per IP.
- `GET /projects/:id`: 400/min. `members/all`: 200/min. Note creation: 60/min. Issue creation:
  200/min.
- Proposed per-plan hourly limits (Free 5,000/h) are **not yet enforced**.

**Rate-limit headers**
- On every response: `RateLimit-Limit`, `RateLimit-Remaining`, `RateLimit-Reset`,
  `RateLimit-Observed`, `RateLimit-Name`.
- On a 429: `Retry-After` and `RateLimit-ResetTime`.
- Application limits such as note and issue creation are not reflected in these headers.

## Projects, groups, members

- **`GET /projects`**
  - Filters: `membership`, `search` (`+` ANDs terms), `search_namespaces`, `simple`, `archived`,
    `min_access_level`, `id_after`.
  - `updated_after` only works with `order_by=updated_at`.
  - Non-admins on gitlab.com see all public projects, so **always pass `membership=true` for
    pickers**.
- **`GET /projects/:id`**
  - `:id` is the numeric id or the URL-encoded path (`a%2Fb%2Fc`).
  - Moved projects redirect GET only, so store the **numeric id**.
  - `statistics=true` (Reporter or higher) gives repository, wiki, LFS, artifact, package and
    registry sizes.
- **Group projects:** `GET /groups/:id/projects` (`include_subgroups`, `with_shared` defaults to
  **true**, so pass `false` for tree layout; `archived`). Also `GET /groups/:id/descendant_groups`.
- **Members:** `GET /projects/:id/members/all` includes inherited members and invited groups, with
  each user once at their highest level. Build the users table from it plus users embedded in other
  objects. `GET /users` needs keyset for 50k+ records.

## Merge requests

<https://docs.gitlab.com/api/merge_requests/>

**List:** `GET /projects/:id/merge_requests`
- `state=all`, `updated_after` (inclusive), `order_by=updated_at`, `sort=asc`, `view=simple`,
  `iids[]`.
- Use `detailed_merge_status`, not the deprecated `merge_status`, and `merge_user`, not `merged_by`.

**Get:** `GET …/merge_requests/:iid`.

**Create:** `POST /projects/:id/merge_requests` (`source_branch`, `target_branch`, `title`).

**Update:** `PUT …/merge_requests/:iid`
- Fields: `title`, `description` (≤ 1,048,576 chars), `add_labels`/`remove_labels` (preferred) or
  `labels` (replace), `milestone_id` (global id, `0` unassigns), `assignee_ids`, `reviewer_ids`
  (replace the list, `0` clears), `state_event` (`close|reopen`), `target_branch`,
  `discussion_locked`, `squash`, `remove_source_branch`.
- **Unknown label names are created** as project labels.
- **Draft:** there is no write parameter. Toggle it with the `Draft: ` title prefix. Responses have
  a `draft` bool.

**Merge:** `PUT …/:iid/merge` (`sha` guard returns 409 on mismatch, `squash`,
`should_remove_source_branch`, `auto_merge`). **Rebase:** `PUT …/:iid/rebase`.

**Approvals:** <https://docs.gitlab.com/api/merge_request_approvals/>
- `GET …/:iid/approvals` (all tiers). `approval_state` and `approval_rules` are Premium.
- `POST …/approve` (optional `sha`) and `POST …/unapprove`.

**Threads:** <https://docs.gitlab.com/api/discussions/>
- List: `GET …/:iid/discussions` (offset). Discussion ids are strings.
- Create: `POST …/discussions`. Reply: `POST …/discussions/:did/notes`. Edit:
  `PUT …/discussions/:did/notes/:nid`.
- Resolve: `PUT …/discussions/:did?resolved=true`.
- Note fields: `type` (`DiscussionNote|DiffNote|null`), `system`, `resolvable`, `resolved`,
  `position` (`base_sha`, `start_sha`, `head_sha`, `old_path`/`new_path`, `old_line`/`new_line`,
  `line_range`).

**Notes API:** `…/:iid/notes`. It doesn't return DiscussionNote items, so use discussions for
threads. Bodies are ≤ 1,000,000 chars.

**Normalization:** saved bodies have `\r` stripped, trailing whitespace trimmed and quick actions
removed. **Lines starting with `/` run as quick actions.**
<https://docs.gitlab.com/user/project/quick_actions/>

**Concurrency:** no ETag or `If-Match`. Only merge and approve take a `sha` guard.

## Issues

<https://docs.gitlab.com/api/issues/>

**List:** `GET /projects/:id/issues`
- `state` (`opened|closed`), `updated_after`, `order_by=updated_at`, `iids[]`, `issue_type`.
- Keyset since 18.3.

**Create / update:** `POST /projects/:id/issues` (title required) and `PUT …/issues/:iid`.
- `description`, `labels`/`add_labels`/`remove_labels`, `milestone_id`, `assignee_ids` (Premium;
  Free uses `assignee_id`), `confidential`, `due_date`, `start_date` (19.1), `state_event`,
  `discussion_locked`.
- EE: `weight`, `epic_id`.
- `issue_type` on update: `issue|incident|test_case`.

**Notes and threads:** `…/issues/:iid/notes` (`activity_filter`) and `…/issues/:iid/discussions`
(create, reply, edit). Resolving is documented for MRs only.

**Work items:**
- Since 18.10 the UI is unified, and `/issues/:iid` URLs redirect to `/work_items/:iid`.
- The REST Issues API is **not deprecated**.
- Newer fields such as status, custom fields and health exist only in WorkItem GraphQL, which is
  still Experiment. They are out of scope for v1.

## Wikis

<https://docs.gitlab.com/api/wikis/>

- `GET /projects/:id/wikis?with_content=true` returns `slug`, `title`, `format`, `content`,
  `encoding`. **No `updated_at` or version**, so detect changes by content hash.
- `GET|PUT|DELETE /projects/:id/wikis/:slug` (URL-encode the slug: `dir%2Fpage`) and
  `POST /projects/:id/wikis` (`title`, `content`, `format` = `markdown|rdoc|asciidoc|org`).
- Attachments: `POST …/wikis/attachments`.
- Group wikis (`/groups/:id/wikis`) are Premium.

## CI/CD

<https://docs.gitlab.com/api/pipelines/> · <https://docs.gitlab.com/api/jobs/>

**Pipelines:** `GET /projects/:id/pipelines`
- `updated_after`, `created_after`, `order_by=updated_at`, `sort`.
- **Child pipelines are excluded unless `source=parent_pipeline`**, so fetch them separately.
- Single pipeline: `GET …/pipelines/:id` (duration, queued_duration). Also `…/test_report_summary`.

**Jobs**
- Per pipeline: `GET …/pipelines/:pid/jobs?include_retried=true` (the default is false).
- Trigger jobs:
  - 19.2+: `GET …/pipelines/:pid/trigger_jobs`.
  - Before 19.2: `…/bridges` (deprecated in 19.2).
- Project jobs: `GET /projects/:id/jobs` has no time filter (keyset, id desc). Prefer jobs per
  changed pipeline. `gled list jobs|artifacts --remote` uses it, capped by `--remote-max`. Each
  job embeds `pipeline` (`id`, `project_id`, `ref`, `sha`, `status`). `scope[]=STATUS`
  filters, and repeated `scope[]` keys mean several statuses; gled sends one and filters the
  rest locally.
- Job JSON carries artifact metadata: `artifacts[]` (`file_type`, `size`, `filename`,
  `file_format`), `artifacts_file`, `artifacts_expire_at`, `archived`, `erased_at`.

**Deleting artifacts** (<https://docs.gitlab.com/api/job_artifacts/>)
- `DELETE /projects/:id/jobs/:job_id/artifacts` returns 204 (Maintainer or higher). It keeps the job
  log.
- `DELETE /projects/:id/artifacts` returns 202 and expires *all* deletable artifacts, with no age
  filter. **Not used by `remove --older-than`.**
- Artifacts locked by "keep latest" are protected.

**Downloads:** `GET …/jobs/:job_id/artifacts` (follow redirects, CDN on gitlab.com).

**Live log** (on demand only): `GET …/jobs/:job_id/trace`.

**Schedules:** `GET …/pipeline_schedules`. Variables are visible to Maintainers and the schedule
owner only.

**Environments and deployments**
- `GET …/environments` (full refresh).
- `GET …/deployments`: `updated_after` **requires `order_by=updated_at`**.

**Variables:** `GET /projects/:id/variables` (Maintainer)
- `key`, `value`, `variable_type`, `protected`, `masked`, `hidden`, `raw`, `environment_scope`,
  `description`.
- Masked values are returned in plaintext. gled drops `value` unless `fetch.ci_variable_values=true`.

## Repository metadata (no source)

- `GET …/repository/branches` and `GET …/repository/tags` (`order_by=name|updated|version`).
- `GET …/protected_branches` and `GET …/protected_tags`.
- `GET …/releases` and `GET /projects/:id/languages`.
- Commits (`…/repository/commits`, `since`) are not fetched in v1.

## Labels, milestones, epics

- **Labels:** `GET /projects/:id/labels` (`include_ancestor_groups` defaults to true, `with_counts`),
  with CRUD. `GET /groups/:id/labels` (`only_group_labels`).
- **Milestones:** `GET /projects/:id/milestones` and `/groups/:id/milestones` (`updated_after`,
  `include_ancestors`), with CRUD.
- **Epics:** REST `GET /groups/:id/epics` (Premium, `updated_after`) is deprecated but frozen;
  removal is tied to v5, and no v5 work is active. GraphQL epics are slated for removal; work items
  replace them. gled syncs epics read-only via REST when they're available.

## Packages & registry

<https://docs.gitlab.com/api/packages/>

**Packages**
- `GET /projects/:id/packages`: `package_type`, `package_name`, `order_by=created_at`, `sort`
  (**defaults to asc**), `status`, `include_versionless`.
  - **Without `status` only `default`, `deprecated` and `error` packages are returned.** `hidden`,
    `processing` and `pending_destruction` need their own `status=` request, and versionless
    packages need `include_versionless=true` (`gled remove packages --all` does both, ADR-0018).
  - `pending_destruction` packages are purged in the background: by the time gled asks for
    their files (or deletes them) GitLab can answer 404. gled leaves them alone and treats a 404 on
    `package_files` or `DELETE` as "already gone" (ADR-0019).
  - `pipeline` (object, with `ref`) is the pipeline that built the package; absent for packages
    published outside CI. The `pipelines` array is deprecated (16.1).
- Files: `GET …/packages/:pid/package_files` (`size`, `file_sha256`).
- `DELETE …/packages/:pid` returns 204, or 403 under protection rules.
- Deleting single package files can leave packages corrupted, so gled doesn't do it.

**Container registry** (possible future `remove images`)
- `GET …/registry/repositories`.
- Bulk delete: `DELETE …/registry/repositories/:rid/tags` (`name_regex_delete`, `keep_n`,
  `older_than`). It's async, limited to once per hour, and never deletes `latest`.

## Sync strategy summary

| Entity | Incremental filter | Strategy |
|--------|-------------------|----------|
| MRs | `updated_after` (offset) | incremental; then refetch discussions and approvals of changed MRs |
| Issues | `updated_after` (keyset 18.3+) | incremental; then refetch discussions of changed issues |
| Pipelines | `updated_after` | incremental within `fetch.pipelines.since`; then refetch jobs of changed pipelines |
| Deployments | `updated_after` + `order_by=updated_at` | incremental |
| Milestones, epics | `updated_after` | incremental (or full; usually small) |
| Labels, branches, tags, protected refs, releases, environments, variables, schedules, members, packages, wiki | none | full refresh |

**Watermarks**
- The watermark is the max server `updated_at` seen minus 5 min. Filters are inclusive, so upsert
  by id.
- URL-encode `+` in timestamps.

**Deletions.** There is no tombstone feed, so reconcile by listing ids (MRs: `view=simple`).

**Verified on GitLab CE 18.11.13 (e2e):** adding, editing or deleting a note and resolving a
thread do **not** change the parent MR's or issue's `updated_at`. `user_notes_count` changes only on
add and delete. gled therefore refetches discussions when the parent changed, when
`GET /projects/:id/events?action=commented&after=YYYY-MM-DD` lists a comment on it (the events carry
`note.noteable_type` and `noteable_iid`), and always for open items (ADR-0015).

**Events `after`** counts whole days and is exclusive: `after=2026-10-21` returns events from
2026-10-22 on. To get the events since a time, ask from the day before and filter.

**Writes.** There is no `If-Match`.
- Before writing: re-GET and compare `updated_at` and a content hash.
- After writing: re-read.
- Validate label names first, since unknown ones get created.
- Flag quick-action lines.

## Deprecations to respect

<https://docs.gitlab.com/api/rest/deprecations/>

- **MRs:**
  - `merge_status`, `merged_by`, `…/changes`, `work_in_progress` and `approvals_before_merge` are
    deprecated.
  - The `wip` filter is deprecated in favour of `draft` (19.0).
- **Issues:** `epic_iid` and `assignee` are deprecated.
- **Notes:** `confidential` became `internal`.
- **Jobs:** `bridges` became `trigger_jobs` (19.2).
- **Packages:** the inline `pipelines` field is deprecated.
- **Projects:** `tag_list` became `topics`, and `*_enabled` became `*_access_level`.
- **Path parameters (19.3+):** non-numeric values in integer params return 400.
