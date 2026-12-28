# Changelog

All notable changes to gled are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and gled uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.20.3] - 2026-12-28

### Fixed

- Labels and other text that look like a number with an uppercase or binary prefix (`0Xa`, `0b11`)
  are now quoted in files. Before, they were read back as numbers, so `gled push` would have
  changed the label `0Xa` to `10`.

### Security

- serde_json 1.0.157 fixes a stack overflow on crafted JSON and two other flaws
  (RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659).
- zbus 5.19.1, used for the Linux keyring, fixes a denial of service over D-Bus
  (RUSTSEC-2026-0724).

## [0.20.2] - 2026-12-05

### Fixed

- `gled follow` no longer shows hundreds of old feed events after a quiet start (plan 0025). When
  nothing happened within `--since`, the second poll fetched the feed without the cutoff.
- `gled follow` keeps the stream in time order: an event that arrives late goes to its place
  instead of the top. Rows from another day show their date (`Oct 21 18:42`).

## [0.20.1] - 2026-12-05

### Fixed

- `gled follow` no longer runs out of file descriptors in group and instance workspaces (plan
  0024). It kept every project's database open (3 descriptors each), so about 80 initialized
  projects exhausted macOS's default limit of 256. Job logs then failed with "nodename nor
  servname provided" and `o` with "Too many open files". At most 16 databases are open now.

## [0.20.0] - 2026-12-05

### Added

- `gled follow`: `d` opens a debug pane with gled's diagnostics as they happen: requests with
  status and duration, retries, waits for a request slot or the rate limit, poll durations, and
  job-log steps and errors (plan 0023).
- Debug logs (`-vv`, `GLED_LOG=gled=debug`) for request slot waits, rate-limit pauses, failed
  requests and job-log downloads.

### Fixed

- `gled follow`: a job log no longer stays on "fetching the log…" forever. Fetch errors show in
  the tab. Transient errors are retried every 3 s. 401, 403 and 404 stop the watcher, and opening
  the job again restarts it. Each fetch has a 15 s deadline.
- `gled follow`: a job log opens right away, even while a slow poll runs (large group or
  instance workspaces).
- `gled follow`: a request gives up after 15 s (or `api.timeout`, if lower) and two attempts,
  instead of retrying for minutes. The next poll retries anyway.
- `gled follow`: warnings no longer garble the TUI. They go to the debug pane.

## [0.19.3] - 2026-12-05

### Fixed

- `gled follow` no longer panics with "reader source not set" on macOS terminals whose input
  comes from `/dev/tty` (plan 0022). crossterm now reads keys there with `select()`, so the TUI
  starts. If a terminal still can't deliver keys, `follow` warns and shows the plain stream.

### Security

- `pin-project-lite` 0.2.19: upstream yanked the earlier 0.2.x releases over macro soundness bugs.

## [0.19.2] - 2026-12-01

### Added

- Static Linux binaries: releases now include `x86_64-unknown-linux-musl` and
  `aarch64-unknown-linux-musl` archives, which run on any distribution. The `-gnu` ones need
  glibc 2.39 or newer.
- Homebrew: `brew install hxmn/taps/gled` installs the release binary with bash, zsh and fish
  completions, on macOS and Linux.

## [0.19.1] - 2026-11-30

### Fixed

- `gled remove packages --all` no longer aborts when GitLab purges packages during the run
  (ADR-0019, plan 0021). Before, one 404 on a package's files stopped everything, including
  `--dry-run`, and nothing was deleted.
  - `pending_destruction` packages are reported as "already pending deletion" and left alone.
    They no longer take a `--keep-latest` slot, which could have made the version that really
    survives a deletion candidate.
  - A 404 on a package's files or on a delete means "already gone": reported with id, name,
    version and status, and the run continues. This also applies to `remove artifacts`.
  - Any other error while reading a size leaves the size unknown (counted as 0) with a warning;
    the run continues and exits 4.
  - JSON gains `already_pending`, `gone` and `size_unknown` on `packages`, and `gone` on results.

## [0.19.0] - 2026-11-30

### Added

- `gled pull` shows live progress on a terminal instead of a spinner that stopped changing
  (plan 0020):
  - In a project: a bar of resource groups done/total and what the running groups are doing,
    e.g. `mrs listing 300`, `issues 40/120`, `ci 12/70` (discussions and pipelines refreshed).
  - In a group or instance root: the root's own steps, then a bar of projects done/total and the
    running projects with their groups.
  - `-q`/`--quiet`, `--json` and non-terminal stderr show nothing, as before.

## [0.18.0] - 2026-11-30

### Added

- `gled remove packages --all` also lists packages that GitLab's default package listing leaves
  out: `hidden`, `processing` and `pending_destruction` packages, and versionless packages
  (ADR-0018, plan 0019). It makes up to four listing requests per project.
- `gled remove packages --ref GLOB` keeps only packages built by a pipeline on a matching ref.
  A leading `!` inverts it: `--ref '!master'` selects every other ref, plus packages published
  outside CI. `--keep-latest` still applies first, so the newest versions are always kept.
- The `remove packages` preview shows which ref built each candidate, with a `by ref` breakdown,
  and a `by status` breakdown when any candidate isn't `default`. JSON candidates gain `ref` and
  `status`.

### Changed

- `gled remove artifacts --ref` accepts the same leading `!` to invert the glob.

## [0.17.1] - 2026-11-30

### Fixed

- `gled remove packages` no longer spends minutes to hours sizing packages (plan 0018). Sizes come
  from the last `gled pull`, and only packages published since then are fetched, concurrently
  (up to `api.concurrency`). The preview says how many sizes came from the last pull. Sizes are
  only shown in the preview and the freed total; they never change what is deleted.

## [0.17.0] - 2026-11-30

### Added

- `gled remove artifacts|packages` shows progress on stderr instead of looking hung while it
  lists every job or package (plan 0017):
  - While scanning: the project (`[i/n]` in group and instance roots), what it is listing, how
    many jobs or packages and pages it has fetched so far, and the elapsed time.
  - While sizing packages: `sizing packages i/n`.
  - While deleting: a bar with deleted/total, elapsed time and ETA.
  - Shown only on a terminal. `-q`/`--quiet` and `--json` hide it, and scripts see no change.

### Security

- Bundled SQLite updated through rusqlite 0.41.1 / libsqlite3-sys 0.39.1 (CVE-2026-119375,
  RUSTSEC-2026-0459).
- tokio 1.53.3 (RUSTSEC-2026-0386), url 2.5.9 (RUSTSEC-2026-0592) and ctutils 0.4.4
  (RUSTSEC-2026-0385).

## [0.16.0] - 2026-10-22

### Added

- `gled list RESOURCE` (alias `gled ls`) lists any mirrored resource (ADR-0017, plan 0016):
  - Resources: mrs, issues, comments, pipelines, jobs, artifacts, packages, deployments,
    environments, schedules, variables (names only), branches, tags, releases, labels,
    milestones, members, wiki and projects. Each has singular and short aliases (`mr`, `pl`,
    `pkg`, `envs`, …). `gled list` alone shows every resource with its row count.
  - Filters: `--state`, `--status`, `--author`, `--assignee`, `--reviewer`, `--label`,
    `--ref GLOB`, `--name TEXT`, `--since`, `--older-than`, `--larger-than` and
    `--smaller-than`.
    - `--where 'COLUMN OP VALUE'` works on any column, with `= != > >= < <= ~ !~`. Values are
      typed by the column: sizes such as `10MiB`, durations, and dates or `7d` for times.
    - A flag that doesn't apply to a resource says which resources it works with.
  - Sorting: `--sort KEY[:asc|desc],…` (multi-key, nulls last) and `--reverse`, then `--limit N`
    or `--all`.
  - Output: per-resource default columns, `--columns a,b` or `+c`, and `--format table|csv|json`
    (`--json` gives an array with every column).
  - Group and instance roots aggregate their projects, with a `project` column.
  - `--remote` lists live from GitLab without touching the workspace. Objects are loaded into an
    in-memory DB, so columns and filters match the local listing. `--remote-max` caps the fetch
    (newest first).

### Changed

- `gled mr list`, `issue list` and `pipeline list` are now shortcuts for `gled list
  mrs|issues|pipelines`.
  - They keep their defaults and their JSON fields, which are now a superset of the old ones.
  - They gain sorting, the new filters, `--remote` and group-root support.
  - `pipeline list` shows 50 rows by default instead of 30.

## [0.15.0] - 2026-10-22

### Added

- `gled follow --websocket` (experimental) also listens on GitLab's WebSocket (GraphQL
  subscriptions over `/-/cable`) and polls as soon as a pipeline or job changes, so CI updates
  show within seconds even with a long `--interval`. It honours `tls.ca_file` and
  `tls.insecure`. The header shows `+ws` while connected. Failures fall back to plain polling
  silently, and reconnects back off.

## [0.14.0] - 2026-10-22

### Added

- `gled follow` opens an interactive monitor on a terminal (lazygit-style keys, `?` lists them
  all; plan 0015):
  - A live activity stream with filter chips (`1`–`8`, `0`), `@` for events involving you,
    incremental `/` search, pause (`p`) and relative times (`t`). Job and pipeline rows update in
    place.
  - Jump labels: every job and pipeline row has a stable two-letter label, and `Space` plus the
    label opens it.
  - Job logs in a bottom panel with tabs, foldable sections with durations, follow mode, search
    (`/`, `n`, `N`), runner timestamps (`s`), zoom (`z`) and resizing (`+`, `-`).
  - Actions, each confirmed first and recorded in the oplog: retry or cancel a job or pipeline,
    approve or unapprove, merge (with squash and delete-branch toggles), comment, and run a
    pipeline with variables. `o` opens the browser and `y` copies the URL (OSC 52).
  - Failures show in red, count in the header and ring the bell (`b`, `--no-bell`).
  - `NO_COLOR` / `--color never` give a monochrome theme; `--ascii` (or a non-UTF-8 locale) uses
    ASCII glyphs and borders.
- The line/NDJSON output stays the default without a terminal or with `--json`.

### Fixed

- `gled follow`: events of one poll are shown in time order across sources.

## [0.13.0] - 2026-10-22

### Added

- `gled follow` streams live activity of the workspace's project, group or instance: MRs, issues,
  comments, pushes, pipelines, jobs and deployments (ADR-0016, plan 0015).
  - It prints one line per event, or NDJSON with `--json`. The interactive TUI follows in the next
    release.
  - It starts with the last hour of activity (`--since`) and then polls every `--interval`
    (default 5s, minimum 2s). Group and instance roots use a single feed for all projects and
    poll pipelines round-robin within a request budget.
  - `--only`/`--hide` choose event kinds, `--mine` keeps events involving you, and `--for` stops
    after a duration.
  - Fetched pipelines, jobs, MRs and issues are written into the workspace, and files are refreshed
    at most every 15 s. `--no-write` turns this off.

## [0.12.0] - 2026-10-22

### Added

- Adaptive rate limiting: when GitLab reports less than 10% of the rate-limit budget left, gled
  spreads the remaining requests until the reset. At zero it waits for the reset.
- `gled job log --follow --timeout DURATION` stops following a job that never finishes (for
  example, one with no runner available).
- `gled --agents` writes a complete guide: every command, the file format, the SQL views, exit
  codes, and a safe testing recipe.
- A performance baseline (`docs/reference/performance.md`).

### Changed

- `gled --help` lists commands in workflow order.
- Clearer error messages:
  - Connection and DNS failures show the root cause once, with a hint.
  - Non-GitLab or HTML answers say so plainly.
  - GitLab's repeated status text is dropped.
  - An unknown project or group names the path.
  - MR, issue and CI actions with a read-only token fail up front with a clear message.

## [0.11.0] - 2026-10-22

### Added

- Offline list and view commands, from the local database:
  - `gled mr list [--state opened|closed|merged|all] [--author] [--reviewer] [--label]`
    and `gled mr view IID`
  - `gled issue list [--state] [--author] [--assignee] [--label]` and `gled issue view IID`
  - `gled pipeline list [--ref] [--status]` and `gled pipeline view ID` (with jobs)
- MR actions: `gled mr approve | unapprove | merge [--squash] [--remove-source-branch] [--auto] |
  rebase | comment -m | close | reopen IID`.
- Issue actions: `gled issue comment | close | reopen IID`.
- CI actions: `gled ci run [--ref] [--var K=V]`, `gled ci retry ID [--job]`,
  `gled ci cancel ID [--job]`.
- `gled job log ID [--follow]` streams a job log, which is never stored.
- Git integration via `repo.path` (`gled config set repo.path /path/to/checkout`):
  - `gled mr create [--title] [--target] [--draft] [--push]` creates an MR from the current
    branch.
  - `gled mr checkout IID` checks out an MR's branch. It never resets an existing local branch;
    fork MRs are fetched from `refs/merge-requests/IID/head`.
  - `gled mr list` shows which MRs have a local branch.
- Every action:
  - asks first (`--yes` skips; exit code 3 without a terminal)
  - is recorded in the `oplog`
  - refreshes the affected item in the database and in its file, merging any local edits

## [0.10.0] - 2026-10-22

### Added

- `gled sql [QUERY|-] [--format table|csv|json] [--schema]` runs read-only SQL over the workspace
  database. The stable views (`v_merge_requests`, `v_mr_flow`, `v_issues`, `v_notes`,
  `v_pipelines`, `v_jobs`, `v_artifacts`, `v_packages`) are documented in `docs/schema.md`. Every
  base table also keeps the full GitLab object in a `raw` JSON column.
- `gled report mr-flow | issues | ci | storage [--since 90d] [--format table|csv|json]`:
  - `mr-flow`: merges per week with median and p90 time to merge and time to first review; open
    and stale MRs; reviewer load
  - `issues`: opened and closed per week; open issue age buckets; open issues per label
  - `ci`: pipelines per week with success rate and median/p90 duration; failure rate and duration
    per job; flaky jobs (failed, then passed on the same commit); slow stages. `--ref` limits it to
    one ref.
  - `storage`: artifact and package bytes by age, job, ref and package; what `remove --older-than
    7d/30d/90d` would free at most
- In group and instance roots, `sql` and `report` run over every project and add a `project`
  column.

## [0.9.0] - 2026-10-22

### Added

- `gled remove artifacts --older-than DURATION [--ref GLOB] [--job GLOB]
  [--no-keep-latest-per-ref] [--dry-run] [--yes]` deletes CI/CD job artifacts older than the
  given age (`7d`, `7d8h`, `2w`, …).
  - Job logs are kept.
  - Artifacts of the latest successful pipeline of each ref are kept by default.
- `gled remove packages --older-than DURATION [--type TYPE] [--name GLOB] [--keep-latest N]
  [--dry-run] [--yes]` deletes old package versions. The newest N versions of every package are
  kept (default 1).
- Both commands work in group and instance roots, across every child project. They show a preview
  first (count, size, breakdown by ref, job or package), ask before deleting, and need `--yes`
  without a terminal (exit code 3 otherwise).
  - Locked or protected items are reported and skipped.
  - Every deletion is recorded in the `oplog`.

## [0.8.0] - 2026-10-22

### Added

- `gled push [PATH...] [--dry-run] [--yes] [--allow-merge] [--allow-delete]` sends local edits
  to GitLab. It can update:
  - MR and issue fields: title, draft, state, labels, milestone, assignees, reviewers, target
    branch, squash, delete-source-branch, confidential, due date, weight, discussion lock
  - descriptions
  - comments: new comments, replies, edits of your own comments, resolving and unresolving threads
- It also merges MRs (`state: merged`, guarded by the head commit), creates MRs and issues from
  `mrs/new/` and `issues/new/`, creates, updates and deletes wiki pages, and creates, updates and
  deletes entries in `labels.yaml` and `milestones.yaml`.
- Push always shows its plan first:
  - It asks before changing anything, and asks again for merges and deletions.
  - Without a terminal it needs `--yes`, plus `--allow-merge` / `--allow-delete` for those
    operations (exit code 3 otherwise).
  - It warns about labels that do not exist yet and about `/quick action` lines
    (`push.quick_actions`).
  - It blocks files with conflicts, unknown users or milestones, and more than one assignee on
    GitLab CE.
- Before writing, push checks that each item is still as you last pulled it. Items that changed on
  GitLab in the meantime are skipped with a hint to pull.
- After pushing, files are rebuilt from the server data. Operations that failed stay in the file,
  so re-running push retries only those and never posts a comment twice. Every operation is
  recorded in the workspace database's `oplog` table.

### Changed

- `gled status` no longer reports gled's own pushes or already-pulled comments as remote changes.

## [0.7.0] - 2026-10-22

### Added

- `gled pull` now merges remote changes into files you edited, instead of skipping them:
  - Fields changed on only one side merge on their own.
  - Labels, assignees and reviewers combine both sides' additions and removals.
  - Description, comment and wiki text is merged line by line.
  - Pending replies, new comments and resolve toggles are always kept.
  - Conflicting fields are recorded in a `conflicts:` block, and conflicting text gets
    `<<<<<<< local` / `>>>>>>> remote` markers.
  - The previous version of a merged file is saved under `.gled/backups/`.
  - Files that do not parse are left untouched and reported.
- `gled status [--offline] [--exit-code]` shows each local file as `M` modified, `A` new,
  `D` deleted, `C` conflict or `!` invalid, with a summary of the changes. It also counts remote
  changes not yet pulled (merge requests, issues, pipelines, new comments). Group and instance
  roots show each project. With `--exit-code` it exits 1 for local changes and 5 for conflicts or
  invalid files.
- `gled diff [PATH...]` shows field-level changes and unified diffs of text.
- `gled restore PATH...` discards local edits (the previous content is backed up).

## [0.6.0] - 2026-10-21

### Added

- `gled pull` writes editable files (format reference in `docs/format.md`):
  - `mrs/active|closed/<iid>-<slug>.md` and `issues/open|closed/<iid>-<slug>.md`, each with YAML
    front matter (title, state, draft, branches, labels, milestone, assignees, reviewers, …),
    the description, and every discussion thread
  - `wiki/<slug>.md` (raw page content)
  - `labels.yaml` and `milestones.yaml`
- Files move between `active`/`closed` when the state changes. Files of items deleted on the
  server are removed. Files you edited are never overwritten.
- `gled mr new TITLE --source BRANCH` and `gled issue new TITLE` scaffold files in `mrs/new/` and
  `issues/new/`.
- `render.system_notes=true` also shows system notes ("added label X") in files.

### Changed

- The `meta` fields and GitLab error details keep the order GitLab uses, instead of being sorted
  alphabetically.

## [0.5.0] - 2026-10-21

### Added

- `gled pull [--full] [--only GROUPS] [--jobs N]` fills the workspace database with project
  data:
  - members and users
  - labels, milestones, branches, tags, protected refs and releases
  - wiki pages
  - MRs and issues with every discussion and note, plus MR approvals
  - pipelines (including child pipelines), jobs, trigger jobs and artifact metadata
  - environments, deployments, pipeline schedules, CI/CD variables and packages
- Incremental pulls after the first one:
  - Only changed items are refetched.
  - Discussions are refreshed for open items, changed items, and items with new comments (taken
    from project events). GitLab does not mark an MR or issue as updated when someone comments.
  - Deletions on the server are detected periodically (`sync.reconcile_every`) or with `--full`.
- CI history is limited to `fetch.pipelines.since` (default 90 days, `all` for everything).
- CI/CD variable values are not stored unless `fetch.ci_variable_values=true`.
- `fetch.artifacts=true` / `fetch.packages=true` download artifact archives and generic package
  files into `.gled/blobs/`, up to `fetch.max_blob_size`.
- Group and instance roots:
  - The root pulls its own group labels, milestones, members and epics (where licensed).
  - Projects that appeared since `init` are initialized automatically.
  - All child projects are pulled in parallel (`pull.jobs`).
- `gled init` now pulls right away (skip with `--no-pull`).
- A partial failure (some resource groups or projects failed) exits with code 4. The failed
  groups are retried in full on the next pull.
- Each pull writes a summary to `.gled/logs/last-pull.json`.

## [0.4.0] - 2026-10-21

### Added

- `gled init [DIR]` binds a directory to a GitLab project, or recursively to a group
  (`--group`) or the instance (`--instance`).
  - Interactive: URL → token → token storage → what to mirror (by path, from a list of your
    projects, or by search).
  - Every prompt has a flag: `--url`, `--token-stdin`, `--token-env`, `--from-glab`, `--store`,
    `--project`, `--search`, `--group`, `--instance`.
  - Recursive init mirrors the namespace tree. `--include`/`--exclude` globs filter projects,
    archived projects are skipped unless `--include-archived`, and children reuse the root's token.
- `gled doctor` checks the workspace, config, proxy settings, connectivity/TLS, token source,
  token validity, scopes and expiry, the GitLab version and keyring availability, with a hint per
  problem.
- `-C` can be repeated; each value is relative to the previous one, as in git.

## [0.3.0] - 2026-10-21

### Added

- `gled auth status | login | logout`. `status` verifies the token against GitLab and shows the
  user, scopes, expiry, GitLab version and read/write access. It warns when the token expires
  within 14 days or is read-only.
- Token storage backends: the workspace database (default), the OS keyring, or a shared
  `~/.config/gled/hosts.toml`. `GLED_TOKEN` or `GITLAB_TOKEN` override the stored token. Child
  workspaces can inherit the token of their group/instance root.
- GitLab API client:
  - pagination, retries with backoff that honour `Retry-After`/`RateLimit-Reset`, and a
    concurrency limit (`api.concurrency`)
  - timeouts (`api.timeout`), extra CA certificates (`tls.ca_file`) and `tls.insecure`
  - clear errors for 401, 403 and 404, and for TLS and connection problems
- GitLab versions older than 18.0 are refused (override: `GLED_ALLOW_UNSUPPORTED=1`).

### Security

- The token is sent as `Authorization: Bearer`, so it is never forwarded when GitLab redirects to
  another host (e.g. an artifact CDN). It is never logged or printed.

## [0.2.0] - 2026-10-21

### Added

- Workspaces: a directory with `.gled/` (database, backups, blobs, logs) is found from any
  subdirectory, like git. Nested group/instance workspaces are recognized as ancestors.
  `.gled/` is private (mode 0700, database 0600) and git-ignored.
- `gled config list [--all] | get | set [--global] | unset [--global]`, with typed validation,
  "did you mean" suggestions and `--json`. Values resolve from `GLED_<KEY>` env vars, the
  workspace, ancestor workspaces, the global `~/.config/gled/config.toml`, then defaults. Every
  key is documented in `docs/config.md`.

### Changed

- Building from source now needs Rust 1.95 or newer.

## [0.1.0] - 2026-10-21

### Added

- `gled --version`, `--changelog` (this version's notes) and `--full-changelog`.
- `gled --agents`: writes a usage guide for coding agents into `AGENTS.md`. Re-running it updates
  only the gled-managed section.
- `gled completions <shell>` for bash, zsh, fish, elvish and PowerShell.
- Global options: `-C <dir>`, `--json`, `-v`/`-q`, `--no-input`, `--color`.
- Documented exit codes: 0 ok, 1 error, 2 usage, 3 confirmation required, 4 partial failure,
  5 blocked.

[Unreleased]: https://github.com/hxmn/gled/compare/v0.12.0...HEAD
[0.12.0]: https://github.com/hxmn/gled/releases/tag/v0.12.0
[0.11.0]: https://github.com/hxmn/gled/releases/tag/v0.11.0
[0.10.0]: https://github.com/hxmn/gled/releases/tag/v0.10.0
[0.9.0]: https://github.com/hxmn/gled/releases/tag/v0.9.0
[0.8.0]: https://github.com/hxmn/gled/releases/tag/v0.8.0
[0.7.0]: https://github.com/hxmn/gled/releases/tag/v0.7.0
[0.6.0]: https://github.com/hxmn/gled/releases/tag/v0.6.0
[0.5.0]: https://github.com/hxmn/gled/releases/tag/v0.5.0
[0.4.0]: https://github.com/hxmn/gled/releases/tag/v0.4.0
[0.3.0]: https://github.com/hxmn/gled/releases/tag/v0.3.0
[0.2.0]: https://github.com/hxmn/gled/releases/tag/v0.2.0
[0.1.0]: https://github.com/hxmn/gled/releases/tag/v0.1.0
