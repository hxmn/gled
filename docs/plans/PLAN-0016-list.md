# PLAN-0016: `gled list` / `gled ls`

- Status: Done (0.16.0, 2026-10-22)
- Milestone: ad hoc (feature)
- Target version: 0.16.0
- Related ADRs: ADR-0017 (decisions), ADR-0006 (data model), ADR-0011 (tests)

## Goal

`gled list RESOURCE` (alias `ls`) lists any mirrored resource, with named filters, a generic
`--where`, multi-key `--sort`, column selection, and table, CSV or JSON output.
- It reads the local DB, or the live API with `--remote`.
- It works in project workspaces and in group and instance roots.
- `mr list`, `issue list` and `pipeline list` become shortcuts for it.

## Resources

| Resource (aliases) | Source | Default sort | Time col | Size col | Name col |
|---|---|---|---|---|---|
| `mrs` (`mr`, `merge-requests`) | `v_merge_requests` | `updated_at:desc` | `updated_at` | | `title` |
| `issues` (`issue`) | `v_issues` | `updated_at:desc` | `updated_at` | | `title` |
| `comments` (`notes`) | `v_notes` without system notes | `created_at:desc` | `created_at` | | `body` |
| `pipelines` (`pipeline`, `pl`) | `v_pipelines` | `id:desc` | `created_at` | | `ref` |
| `jobs` (`job`) | `v_jobs` | `id:desc` | `created_at` | `artifacts_size` | `name` |
| `artifacts` (`artifact`) | `v_artifacts` | `created_at:desc` | `created_at` | `size` | `job` |
| `packages` (`package`, `pkg`) | `v_packages` | `created_at:desc` | `created_at` | `size` | `name` |
| `deployments` (`deploys`) | `deployments` + `users` | `id:desc` | `created_at` | | `environment` |
| `environments` (`envs`) | `environments` | `name` | `updated_at` | | `name` |
| `schedules` | `pipeline_schedules` + `users` | `id` | | | `description` |
| `variables` (`vars`) | `ci_variables` (never the value) | `key` | | | `key` |
| `branches` (`branch`) | `branches` | `commit_date:desc` | `commit_date` | | `name` |
| `tags` (`tag`) | `tags` | `created_at:desc` | `created_at` | | `name` |
| `releases` (`release`) | `releases` + `users` | `released_at:desc` | `released_at` | | `tag_name` |
| `labels` (`label`) | `labels` | `name` | | | `name` |
| `milestones` (`milestone`) | `milestones` | `due_date:desc` | `updated_at` | | `title` |
| `members` (`member`) | `members` + `users` | `username` | | | `username` |
| `wiki` | `wiki_pages` (with size) | `slug` | | `size` | `title` |
| `projects` (`project`) | root `projects_index`, or `project` | `path` | `last_activity_at` | | `path` |

Named flag columns:
- `--state`: mrs, issues, milestones, environments.
- `--status`: pipelines, jobs, deployments, packages. It takes a comma list.
- `--author`: `author` (mrs, issues, comments, releases, branches) or `user` (pipelines, jobs,
  deployments).
- `--assignee`: mrs, issues. `--reviewer`: mrs. `--label`: mrs, issues (comma-list contains).
- `--ref`: pipelines, jobs, artifacts, deployments, schedules.

## Code

- `src/list/mod.rs`:
  - `Resource` registry (SQL, aliases, default columns and sort, flag columns, remote support).
  - `Query` (filters, sort, limit) and `apply(&mut Table)`.
  - The `--where` parser and value typing, sort key parsing, and text cell formatting.
- `src/list/remote.rs`: fetch per resource into an in-memory `Store` with the `data::*` functions,
  respecting `--remote-max`.
- `src/api/endpoints/data.rs`: `project_jobs(pid)`, from
  <https://docs.gitlab.com/api/jobs/#list-project-jobs>.
- `src/store/mod.rs`: `Store::in_memory()`.
- `src/cli/list.rs`: `ListArgs` (also flattened into `mr|issue|pipeline list`), targets (via
  `sql::targets`), and output (`sql::print` style). The `local` column for MRs with `repo.path` is
  kept.
- Small details:
  - Text truncates `title`/`body`/`description` to 60 columns.
  - Booleans show as `yes`/blank.
  - A footer `50 of 312 shown (--all for everything)` goes to stderr in text mode.

## Tests

- **Unit:** the `--where` parser and typed comparisons (numbers, sizes, durations, globs, nulls,
  booleans); sort key parsing and multi-key ordering with nulls last; flag/resource validation;
  cell formatting.
- **Integration (wiremock fixtures, pulled workspace):**
  - every resource lists, as text and JSON;
  - filters (`--state`, `--status`, `--ref`, `--name`, `--larger-than`, `--where`);
  - `--sort` and `--reverse`, `--limit`/`--all`, `--columns`;
  - `ls` alias; `mr list` compatibility; group root aggregation;
  - `--remote` gives the same rows as local for MRs, pipelines, jobs and packages, with no writes;
  - inapplicable flags give exit code 2.
- **E2E:** `ls jobs --remote --status success` and `ls artifacts --remote` against the container.

## Steps

1. Registry, engine and CLI, local mode, shortcuts.
2. Remote mode.
3. Docs (README, AGENTS template, changelog), then 0.16.0.

## Acceptance criteria

- [x] `scripts/check.sh` and e2e pass.
- [x] Every resource lists in a project workspace and a group root, locally and with `--remote`
      (except comments).
- [x] The old list commands keep their defaults and JSON fields.

## Outcome

- The text cells use `report::cell` (now public) for everything not otherwise formatted.
- The captured fixture jobs have no artifacts, so `tests/cli_list.rs` gives pipeline 7's build
  job an archive (and a trace, which the listing excludes).
- `artifacts_size` on jobs includes the trace, which is why e2e jobs show ~3 KiB while
  `ls artifacts` is empty there.
