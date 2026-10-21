# Plan 0005: M3 — `gled init` and `gled doctor`

- Status: Done
- Milestone: M3 (plan 0001)
- Target version: 0.4.0
- Related ADRs: ADR-0002, ADR-0003, ADR-0004, ADR-0005, ADR-0009

## Goal

`gled init` binds a directory to a GitLab project, or recursively to a group or the whole instance.
It gets there interactively (URL → token → storage backend → target) or entirely from flags. It
persists credentials and entity metadata, and prints the next step. `gled doctor` diagnoses
connectivity, TLS, token and workspace problems, which helps testing in other environments.

## Key decisions

Covered by ADR-0002 and ADR-0003. Implementation details picked here:

- **Where init may run.** It refuses if the target directory already is a workspace, or if it lies
  inside a *project* workspace. Inside a group or instance root it is allowed: the new workspace
  nests, and the default backend becomes `inherit` when the root has credentials for the same host.
- **Token sources for init, in order:**
  1. `--token-stdin`
  2. `--token-env VAR`
  3. `GLED_TOKEN` or `GITLAB_TOKEN`
  4. an existing credential for the host (hosts file, ancestor workspace)
  5. glab's config: interactive runs are offered it; with `--no-input` it is used only if
     `--from-glab` is passed
  6. a masked prompt
- **Storage backend.** `--store db|keyring|hosts-file` (`inherit` is chosen automatically, see
  above). Interactive runs show a Select with db first; keyring is listed only when available. The
  token is stored even if it came from an env var: init is the explicit "persist credentials" step.
  Child workspaces of recursive inits always use `inherit`.
- **Interactive target selection.**
  1. A Select: "A project", "A group (recursive)", "The whole instance (recursive)".
  2. For a project, a text prompt: a full path, or part of a name to search, with empty listing
     your projects.
  3. An exact path is looked up with `GET /projects/:path`. Otherwise
     `GET /projects?membership=true&search=…&simple=true` (or no search, ordered by
     `last_activity_at`) feeds a fuzzy Select, capped at 500 entries.
  - Non-interactive: `--project PATH|ID`, `--group PATH|ID`, `--instance`, and `--search TEXT`,
    which picks the single match and errors on zero or several matches.
- **Recursive project listing.**
  - Group: `GET /groups/:id/projects?include_subgroups=true&with_shared=false` (keyset is not
    available, so offset pagination). Archived projects are excluded unless `--include-archived`.
  - Instance: `GET /projects` with keyset pagination (`order_by=id`), `membership=true`, unless
    `--all-visible`, which needs an admin on self-managed (refused on gitlab.com).
  - `--include GLOB` and `--exclude GLOB` (globset) match the full `path_with_namespace`.
    Excludes win.
- **Directory mapping.** A child goes at `<root>/<path relative to the root group>`, or
  `<root>/<full path>` for an instance root. Path segments are validated (no `.`, `..` or empty
  segments). A child directory that is already a workspace for the same project is skipped and
  reported. One for a different project is an error.
- **Metadata stored by init (new migration `0002_entities_index.sql`):**
  - `project`: a single row with id, path, name, default_branch, web_url, archived, visibility, raw
    and synced_at.
  - `group_info`: a single row (group workspaces).
  - `projects_index`: for group and instance roots, with id, path, local_dir, archived, raw.
  - Workspace `meta` gets `base_url`, `host`, and `project_id`/`project_path` or
    `group_id`/`group_path`.
- **Pull.** M3 ends with "Next: run `gled pull`". `--no-pull` is accepted and stored now, and M4
  will make init pull by default.
- **`gled doctor` checks** (each OK, WARN, FAIL or SKIP, with a hint):
  - gled version
  - workspace found, kind, DB opens and migrates, modes 0700/0600
  - config loads; tls.insecure in effect gives a WARN
  - instance known
  - proxy env vars (informational)
  - HTTPS reachability and TLS, via an unauthenticated `GET /api/v4/version`, where 401 counts as
    reachable
  - token resolved and its source
  - token verification: user, scopes, expiry
  - GitLab version gate
  - keyring availability
  - Exit 1 if any check FAILs. `--json` gives an array of checks.

## Design

- `src/store/migrations/0002_entities_index.sql`, plus `src/store/entities.rs` for project, group
  info and project index upserts.
- `src/api/endpoints/projects.rs`: `get_project(id_or_path)`, `list_membership(search)`,
  `list_all(keyset, membership)`. `src/api/endpoints/groups.rs`: `get_group`, `group_projects`.
  Each has a doc link.
- `src/api/models.rs`: `Project` and `Group` (lenient), kept alongside the raw JSON.
- `src/init/mod.rs`: the logic, which is pure apart from API calls and testable.
  - `InitRequest` holds the resolved inputs.
  - `plan_children(root_path, projects, filters) -> Vec<Child>` maps projects to directories.
  - `execute()` creates the workspaces and writes the metadata.
- `src/cli/init.rs`: flag parsing and prompts. Every prompt has a flag. With `--no-input`, any
  missing value is an error that names the flag.
- `src/cli/doctor.rs`: the checks.
- `src/ui.rs`: `interactive(ctx)` (stdin and stderr are TTYs and `--no-input` is not set) and
  helpers around inquire.

## Tests

- Unit tests: child path mapping (relative to the group, instance full paths, bad segments),
  include/exclude filters, and token-source precedence for init.
- Integration tests (wiremock):
  - `init --project` by path, and by `--search` with one match or several (error)
  - `init --group` with subgroups, an archived project skipped, and `--exclude`
  - `init --instance`
  - re-init refused
  - nested init inside a group root inherits credentials
  - `--no-input` with a missing flag names the flag
  - `doctor --json` with a good and a bad token
- E2E: init a seeded project and group on the container. Seeding is minimal: a group with a
  subgroup and 2 projects, created by `scripts/e2e-gitlab.sh seed`.

## Acceptance criteria

- [x] fmt, clippy, tests and deny are green; e2e init passes.
- [x] Interactive and non-interactive paths work. Every prompt has a flag.
- [x] Version 0.4.0, with a changelog entry; the AGENTS template and README are updated.
