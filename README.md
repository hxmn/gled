# gled: GitLab EDitor

gled mirrors a GitLab project, group or whole instance into a local directory:

- **Database.** Every MR, issue, discussion, wiki page, label, milestone, branch, tag, release,
  pipeline, job, environment, deployment, CI variable (keys only by default) and package goes into
  a SQLite database.
- **Editable files.** MRs, issues, wiki pages, labels and milestones become markdown and YAML files
  you (or a coding agent) can edit.
- **Push.** `gled push` sends your edits back, after showing a plan and asking.
- **Merge.** `gled pull` merges remote changes into your edits, much as git does.
- **On top of that:**
  - glab-style actions (approve, merge, comment, run pipelines, follow job logs, check out MR
    branches)
  - offline SQL and reports
  - cleanup of stale artifacts and packages

It works with GitLab 18.0 and newer (CE and EE), self-managed or gitlab.com, on Linux and macOS.

## Install

Every release on [GitHub](https://github.com/hxmn/gled/releases) has binaries for Linux and macOS
(x86_64 and aarch64). To build from source (Rust 1.95+):

```sh
cargo install --git https://github.com/hxmn/gled
```

From a clone, `make install` also installs completions for your login shell: bash
(`~/.local/share/bash-completion/completions`), zsh (a user directory already in your `$fpath`,
such as oh-my-zsh's `custom/completions`) or fish (`~/.config/fish/completions`). Use
`COMPLETIONS_SHELL=zsh` to choose the shell, `NO_COMPLETIONS=1` to skip them, or
`make completions` on its own. By hand: `gled completions zsh > "${fpath[1]}/_gled"`.

## Quick start

```sh
mkdir web && cd web
gled init          # asks for the GitLab URL, a personal access token (scope `api`), where to keep
                   # the token, and what to mirror; then pulls everything
gled status        # local edits and remote changes
$EDITOR mrs/active/12-add-login-page.md   # change labels, reply to a thread, ...
gled diff          # what you changed, field by field
gled push          # shows the plan, asks, applies it
gled pull          # later: fetch updates; merges with any local edits
```

Scripted setup (CI, agents):

```sh
echo "$TOKEN" | gled --no-input init web --url https://gitlab.example.com \
    --token-stdin --project acme/web
gled --no-input init acme --url https://gitlab.example.com --token-env GITLAB_TOKEN \
    --group acme --exclude 'acme/legacy-*'     # a whole group, one directory per project
```

## The workspace

```
.gled/                          database, backups, downloads, logs (managed by gled)
mrs/active|closed/<iid>-<slug>.md
issues/open|closed/<iid>-<slug>.md
mrs/new/, issues/new/           files to create on push (`gled mr new`, `gled issue new`)
wiki/<slug>.md                  wiki pages
labels.yaml, milestones.yaml
```

An MR file has YAML front matter (title, state, draft, labels, milestone, assignees, reviewers,
…), then the description, then every discussion thread. In a thread you can:
- reply under `<!-- gled:reply -->`
- tick `[x]` to resolve it
- edit your own comments

New comments go under `<!-- gled:new -->`. The full format is in [docs/format.md](docs/format.md).

Group and instance roots mirror the namespace tree, and commands run there apply to every
project.

## Commands

| | |
|---|---|
| `gled init [DIR]` | Bind a directory to a project (`--project`/`--search`), a group (`--group`) or the instance (`--instance`). Every prompt has a flag. |
| `gled pull [--only GROUPS] [--full]` | Fetch data. Incremental after the first run. Merges remote changes into edited files. Shows live progress on a terminal (`-q` hides it). |
| `gled status [--offline] [--exit-code]` | `M` modified, `A` new, `D` deleted, `C` conflict, `!` invalid; plus remote changes not pulled yet |
| `gled diff [PATH…]`, `gled restore PATH…` | Field-level diff; discard local edits |
| `gled push [PATH…] [--dry-run] [--yes] [--allow-merge] [--allow-delete]` | Send edits. Plan first, freshness checks, never duplicates comments on re-run. |
| `gled list RESOURCE` (`gled ls`) | List mrs, issues, comments, pipelines, jobs, artifacts, packages, deployments, environments, schedules, variables, branches, tags, releases, labels, milestones, members, wiki or projects, with filters, `--sort` and `--columns`; `--remote` asks GitLab live |
| `gled mr list\|view\|new\|create\|checkout\|approve\|unapprove\|merge\|rebase\|comment\|close\|reopen` | Merge requests |
| `gled issue list\|view\|new\|comment\|close\|reopen` | Issues |
| `gled pipeline list\|view`, `gled ci run\|retry\|cancel`, `gled job log [--follow]` | CI/CD |
| `gled follow [--only KINDS\|--hide KINDS] [--mine] [--since 1h] [--interval 5s]` | Live activity stream of the project, group or instance (lines, or NDJSON with `--json`) |
| `gled sql QUERY`, `gled report mr-flow\|issues\|ci\|storage` | Offline analysis ([docs/schema.md](docs/schema.md)) |
| `gled remove artifacts\|packages --older-than 7d` | Clean up storage (progress while scanning, preview, then confirm) |
| `gled auth status\|login\|logout`, `gled doctor` | Token management; diagnose TLS, proxy, token and version problems |
| `gled config list\|get\|set\|unset [--global]` | Settings ([docs/config.md](docs/config.md)) |
| `gled --version`, `--changelog`, `--full-changelog`, `--agents`, `completions SHELL` | Meta |

Examples:

```sh
gled mr list --state all --label backend
gled ls                                              # every resource with its row count
gled ls jobs --status failed --ref 'release/*' --since 7d
gled ls artifacts --larger-than 50MiB --sort size:desc --columns +expire_at
gled ls mrs --reviewer alice --where 'detailed_merge_status=mergeable'
gled ls pipelines --remote --status running          # live from GitLab, nothing stored
gled mr approve 12 && gled mr merge 12 --squash
gled ci run --ref main --var DEPLOY=1 && gled job log 345 --follow
gled follow --only pipeline,job --mine
gled config set repo.path ~/src/web && gled mr create --push && gled mr checkout 12
gled sql "SELECT author, avg(hours_to_merge) FROM v_merge_requests WHERE state = 'merged' GROUP BY author"
gled report ci --ref main --since 30d
gled remove artifacts --older-than 30d --dry-run
gled remove packages --older-than 14d --all --ref '!master' --dry-run   # every status, all refs but master
```

## Live monitor

`gled follow` in a project, group or instance workspace opens a live view of what happens there:
MRs, issues, comments, pushes, pipelines, jobs and deployments.

```
 gled follow · acme (group, 12 projects) · gitlab.example.com       ● live 5s   412/2000   14:02:31
 1●MR  2●Issue  3●Comment  4●Pipeline  5●Job  6●Push  7●Deploy  8●Other  @mine            ✗ 3
╭ Activity ──────────────────────────────────────────────────────────────────── 342 · ⇡ live ╮
│ 14:02:29 ✗ job      web  test:unit #9123 failed · main · 2m13s                        [ad] │
│ 14:02:20 ◐ pipeline web  #812 running · feat/login · 4/9 jobs                         [as] │
│ 14:01:58 » comment  api  !45 bob: Should this be async?                                    │
```

| Keys | |
|---|---|
| `j` `k` `g` `G` | Move; `g` returns to the live top |
| `1`–`8`, `0`, `@`, `/` | Toggle kinds, show all, only mine, search |
| `Space` + label, `Enter` | Open a job log (or a pipeline's jobs, an MR's details) |
| `r` `x` `a` `u` `M` `c` `R` | Retry, cancel, approve, unapprove, merge, comment, run a pipeline (each asks first) |
| `o` `y` | Open in the browser, copy the URL |
| `Tab`, `[` `]`, `Enter`, `z` | Log panel: focus, switch tabs, fold a section, zoom |
| `p` `t` `b` `?` `q` | Pause, relative times, bell, all keys, quit |

Without a terminal, or with `--json`, it prints one line (or JSON object) per event instead:
`gled --json follow --only pipeline,job --for 10m | jq …`. Fetched data is written into the
workspace as it arrives (`--no-write` turns that off). `--websocket` (experimental) adds GitLab's
WebSocket subscriptions, so pipeline and job changes show within seconds.

## Safety

- **Confirmation.** Everything that changes GitLab shows what it will do and asks first. Scripts
  pass `--yes`. Merges and deletions in `push` additionally need `--allow-merge` /
  `--allow-delete`. Without a terminal and without `--yes`, gled exits with code 3 and changes
  nothing.
- **Freshness.** `push` checks that every item is still as you last pulled it, and skips items that
  changed on GitLab in the meantime.
- **Backups and audit.** Merged and restored files are backed up under `.gled/backups/`. Every
  server change is logged in the database (`oplog` table).
- **Secrets.** CI/CD variable values are not stored unless `fetch.ci_variable_values=true`.
  Artifacts and package files are only downloaded with `fetch.artifacts` / `fetch.packages`.
- **Token storage.** The token lives in the workspace database (mode 0600, git-ignored), in the OS
  keyring, or in `~/.config/gled/hosts.toml`. You choose at `init`. `GLED_TOKEN` and `GITLAB_TOKEN`
  override it.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | OK |
| 1 | Error |
| 2 | Usage error |
| 3 | Confirmation required (no TTY and no `--yes`) |
| 4 | Partial failure (some operations or projects failed, or items changed remotely) |
| 5 | Blocked by conflicts or invalid files |

## Coding agents

Run `gled --agents` in a workspace. It writes `AGENTS.md`, a guide that teaches Claude Code,
Codex and others how to drive and test gled safely.

## Development

```sh
make help      # list targets
make build     # release binary in target/release/gled
make install   # install into ~/.cargo/bin (PREFIX=/usr/local for /usr/local/bin)
make run ARGS="status --offline"
make test      # offline test suite
make lint      # rustfmt check + clippy -D warnings
make check     # the full pre-commit gate (scripts/check.sh)
make e2e       # end-to-end tests against a throwaway GitLab in Docker
```

Conventions are in [AGENTS.md](AGENTS.md), decisions in [docs/adrs](docs/adrs/README.md), plans in
[docs/plans](docs/plans/README.md), the GitLab API notes in [docs/reference](docs/reference/), and
the performance baseline in
[docs/reference/performance.md](docs/reference/performance.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.
