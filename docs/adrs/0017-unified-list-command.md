# ADR-0017: A unified `gled list` command

- Status: Accepted
- Date: 2026-10-22
- Deciders: hxmn

## Context

The owner wants one command to list artifacts, jobs, pipelines, MRs, issues and the other mirrored
resources, with sorting and filtering, and the alias `gled ls`.

Before this ADR, three list commands existed: `mr list`, `issue list` and `pipeline list`.
- They work only in project workspaces.
- They have a few fixed filters each and no sorting.
- Other resources were reachable only through `gled sql`.

## Decision

### Command

- `gled list RESOURCE`, with the visible alias `gled ls`. Without a resource it prints the
  available resources and their row counts.
- Resources, each with singular and short aliases:
  - `mrs`, `issues`, `comments`
  - `pipelines`, `jobs`, `artifacts`, `packages`, `deployments`, `environments`, `schedules`,
    `variables`
  - `branches`, `tags`, `releases`, `labels`, `milestones`, `members`, `wiki`, `projects`
- **Scope.** It works in project workspaces and in group and instance roots. A root aggregates its
  child projects and adds a leading `project` column, as `gled sql` does. `projects` lists the
  root's index, or the project itself in a project workspace.

### Data source: local DB by default, `--remote` for a live view

- **Default: the workspace DB.** Offline and instant. Each resource is a fixed SQL query over the
  `v_*` views or the entity tables.
- **`--remote`: a live, read-only fetch from the API.**
  - Objects are loaded into an **in-memory SQLite DB** with the same `data::*` functions `pull`
    uses.
  - The same query then runs on that DB. The columns, filters and sorting are therefore identical
    in both modes.
  - The workspace is not written.
  - Server-side filters are passed where the API supports them: state for MRs and issues, ref and
    status for pipelines and jobs.
  - The fetch stops after `--remote-max` objects (default 1000, newest first), with a warning when
    it truncates.
  - `comments` are local only: fetching them needs one request per MR or issue.

### Filters: named flags plus `--where`

- **Named flags** map to one column of each resource:
  - `--state`, `--status`, `--author`, `--assignee`, `--reviewer`, `--label` (repeatable)
  - `--ref GLOB`, `--name GLOB`
  - `--since DURATION`, `--older-than DURATION` (on the resource's time column)
  - `--larger-than SIZE`, `--smaller-than SIZE` (on its size column)
- A flag that does not apply to the resource is a usage error that lists the resources it does
  apply to.
- **`--where 'COLUMN OP VALUE'`** (repeatable, all must match) works on any output column.
  - Operators: `= != > >= < <= ~ !~`, where `~` is a case-insensitive glob.
  - Values are typed by the column: sizes accept units (`10MiB`), and time columns accept a date
    or a duration ago (`7d`).
- MRs and issues default to `--state opened`, as before. `--state all` lifts it.

### Sorting: `--sort KEY[:asc|desc],…`

- Multi-key, and any output column can be a key.
- Each resource has a default order: MRs and issues by `updated_at:desc`, CI by `id:desc`,
  artifacts by `created_at:desc`, and so on.
- `--reverse` flips the final order. Nulls always sort last.
- Then `--limit N` (default 50) or `--all`.

### Output

- Text is a table of per-resource default columns. Times are shortened, sizes shown as `1.5 MiB`
  and durations as `2m13s`.
- `--columns a,b` picks columns; `--columns +web_url` adds columns to the defaults.
- `--json` (or `--format json`) prints a bare array of objects with every column. `--format csv`
  is also available.

### Existing commands

`mr list`, `issue list` and `pipeline list` become shortcuts for `list mrs|issues|pipelines`.
- They take the same flags.
- Their defaults and JSON fields stay a superset of the old ones.
- They gain sorting, the new filters, `--remote` and group-root support.

## Consequences

- One filter and sort engine works on rows, so local and remote output stay identical.
- Filtering happens in Rust after a full SELECT. That is fine at mirror sizes (100k rows), and
  simpler than generating SQL for every filter.
- `--remote` needs a token and network access. The list endpoints return fewer fields than the
  detail endpoints, so for example remote pipelines have no duration or user. Those columns are
  empty.
- CI variable values are never listed. Use `gled sql` if they were fetched on purpose.

## Alternatives considered

- **Live API only.** Rejected: slow, rate-limited and useless offline.
- **Leaving the old list commands as they are.** Rejected: two implementations with different
  flags.
- **SQL generation per filter.** Rejected: more code paths, and `--remote` would still need the
  same engine.
- **`--sort -KEY`.** Rejected: a leading hyphen clashes with flag parsing.
