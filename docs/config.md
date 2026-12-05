# Configuration

<!-- Generated from src/config/registry.rs; run `GLED_UPDATE_DOCS=1 cargo test config_docs` to update. -->

Set values with `gled config set KEY VALUE` (current workspace) or
`gled config set --global KEY VALUE` (`$XDG_CONFIG_HOME/gled/config.toml`).

Resolution order, highest first: command-line flag, `GLED_<KEY>` environment variable,
current workspace, ancestor workspaces (group/instance roots), global file, default.

Durations look like `30s`, `90d`, `7d8h`, `2w`. Sizes look like `500KiB`, `100MiB`, `2GiB`.

| Key | Type | Default | Scope | Env var | Description |
|-----|------|---------|-------|---------|-------------|
| `api.concurrency` | integer 1..=64 | `8` | any | `GLED_API_CONCURRENCY` | Maximum GitLab API requests in flight per host. |
| `api.timeout` | duration | `30s` | any | `GLED_API_TIMEOUT` | Timeout for a single API request (`gled follow` uses at most 15s). |
| `fetch.approvals` | bool | `true` | any | `GLED_FETCH_APPROVALS` | Fetch MR approvals (one request per changed MR). |
| `fetch.artifacts` | bool | `false` | any | `GLED_FETCH_ARTIFACTS` | Download CI job artifact archives into `.gled/blobs/`. Artifact metadata is always synced. |
| `fetch.ci_variable_values` | bool | `false` | any | `GLED_FETCH_CI_VARIABLE_VALUES` | Also store CI/CD variable values (secrets!) in the database. By default only keys and flags are stored. |
| `fetch.max_blob_size` | size | `100MiB` | any | `GLED_FETCH_MAX_BLOB_SIZE` | Skip downloading artifacts or package files larger than this. |
| `fetch.packages` | bool | `false` | any | `GLED_FETCH_PACKAGES` | Download package files into `.gled/blobs/`. Package metadata is always synced. |
| `fetch.pipelines.since` | duration or `all` | `90d` | any | `GLED_FETCH_PIPELINES_SINCE` | How far back to fetch pipelines and jobs (`all` for the full history). |
| `fetch.resource_events` | bool | `false` | any | `GLED_FETCH_RESOURCE_EVENTS` | Fetch label/state/milestone events of MRs and issues (richer flow reports, more requests). |
| `fetch.users` | `members` \| `all` | `members` | any | `GLED_FETCH_USERS` | `members`: project members plus users referenced by fetched data. `all`: every user (admin token, instance workspace). |
| `pull.jobs` | integer 1..=32 | `4` | any | `GLED_PULL_JOBS` | Projects pulled in parallel in a group or instance workspace. |
| `push.quick_actions` | `warn` \| `block` \| `allow` | `warn` | any | `GLED_PUSH_QUICK_ACTIONS` | What to do when pushed text contains `/quick-action` lines, which GitLab executes. |
| `render.system_notes` | bool | `false` | any | `GLED_RENDER_SYSTEM_NOTES` | Render system notes ("added label X") in MR/issue files. They are always in the database. |
| `repo.path` | path | unset | project | `GLED_REPO_PATH` | Path to a local git checkout of the project's source code (git integration). |
| `sync.reconcile_every` | duration | `7d` | any | `GLED_SYNC_RECONCILE_EVERY` | How often `pull` lists all ids to detect items deleted on the server. |
| `tls.ca_file` | path | unset | any | `GLED_TLS_CA_FILE` | PEM file with extra CA certificates, added to the system trust store. |
| `tls.insecure` | bool | `false` | any | `GLED_TLS_INSECURE` | Disable TLS certificate verification. Dangerous; gled warns on every run. |
