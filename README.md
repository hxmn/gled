<div align="center">

# gled

### GitLab, as files.

Mirror a GitLab project, group or whole instance into a local directory.<br>
Edit MRs and issues as markdown, push changes back, query everything offline with SQL.

[![CI](https://github.com/hxmn/gled/actions/workflows/ci.yml/badge.svg)](https://github.com/hxmn/gled/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/hxmn/gled?sort=semver&color=blue)](https://github.com/hxmn/gled/releases/latest)
[![License](https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-green)](#license)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-orange?logo=rust)](https://www.rust-lang.org)
[![GitLab](https://img.shields.io/badge/GitLab-18.0%2B-FC6D26?logo=gitlab&logoColor=white)](https://docs.gitlab.com)

[Install](#install) · [Quick start](#quick-start) · [Workspace](#the-workspace) · [Commands](#commands) · [Live monitor](#live-monitor) · [Safety](#safety) · [Agents](#built-for-coding-agents)

</div>

---

```sh
gled init                                  # mirror a project, group or instance
$EDITOR mrs/active/12-add-login-page.md    # relabel, reply to a thread, resolve it
gled push                                  # see the plan, confirm, done
```

## Why gled

<table>
<tr>
<td width="50%" valign="top">

**🗂️ Everything local**<br>
MRs, issues, discussions, wiki, labels, milestones, branches, tags, releases, pipelines, jobs,
environments, deployments, CI variables (keys only by default) and packages, in one SQLite
database.

</td>
<td width="50%" valign="top">

**✍️ Edit as files**<br>
MRs, issues, wiki pages, labels and milestones become markdown and YAML. Use your editor, `grep`,
`sed`, or a coding agent.

</td>
</tr>
<tr>
<td valign="top">

**🔁 A git-like round trip**<br>
`status`, `diff`, `push`, `pull`. Remote changes merge into your local edits, and conflicts are
marked, not lost.

</td>
<td valign="top">

**📊 Offline analysis**<br>
Read-only SQL over stable `v_*` views, plus built-in reports for MR flow, issues, CI and storage.

</td>
</tr>
<tr>
<td valign="top">

**⚡ glab-style actions**<br>
Approve, merge, comment, run and retry pipelines, follow job logs, check out MR branches.

</td>
<td valign="top">

**📡 Live monitor**<br>
A terminal UI that streams MRs, pipelines, jobs and deployments across a whole group, with job
logs and confirmed actions.

</td>
</tr>
</table>

Works with **GitLab 18.0+** (CE and EE), self-managed or gitlab.com, on **Linux and macOS**.

## How it works

```mermaid
flowchart LR
    GL[(GitLab)] -- "gled pull" --> DB[(".gled/ SQLite")]
    DB -- render --> F["mrs/ · issues/ · wiki/<br>labels.yaml · milestones.yaml"]
    F -- "you or an agent edit" --> F
    F -- "gled status / diff" --> P{{"plan"}}
    P -- "gled push (confirm)" --> GL
    DB -- "gled sql / report" --> A["offline analysis"]
```

## Install

**Homebrew** (macOS and Linux), with bash, zsh and fish completions:

```sh
brew install hxmn/tap/gled
```

**Prebuilt binaries.** Every [release](https://github.com/hxmn/gled/releases) ships binaries for
Linux and macOS, on x86_64 and aarch64. On Linux, the `-musl` archives are static and run on any
distribution; the `-gnu` ones need glibc 2.39 or newer.

**From source** (Rust 1.95+):

```sh
cargo install --git https://github.com/hxmn/gled
```

<details>
<summary><b>Shell completions</b></summary>

From a clone, `make install` also installs completions for your login shell:

- bash: `~/.local/share/bash-completion/completions`
- zsh: a user directory already in your `$fpath`, such as oh-my-zsh's `custom/completions`
- fish: `~/.config/fish/completions`

`COMPLETIONS_SHELL=zsh` picks the shell, `NO_COMPLETIONS=1` skips them, and `make completions`
runs that step alone. By hand: `gled completions zsh > "${fpath[1]}/_gled"`.

</details>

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

<details>
<summary><b>Scripted setup (CI, agents)</b></summary>

```sh
echo "$TOKEN" | gled --no-input init web --url https://gitlab.example.com \
    --token-stdin --project acme/web
gled --no-input init acme --url https://gitlab.example.com --token-env GITLAB_TOKEN \
    --group acme --exclude 'acme/legacy-*'     # a whole group, one directory per project
```

</details>

## The workspace

```
.gled/                          database, backups, downloads, logs (managed by gled)
mrs/active|closed/<iid>-<slug>.md
issues/open|closed/<iid>-<slug>.md
mrs/new/, issues/new/           files to create on push (`gled mr new`, `gled issue new`)
wiki/<slug>.md                  wiki pages
labels.yaml, milestones.yaml
```

An MR file has YAML front matter (title, state, draft, labels, milestone, assignees, reviewers, …),
then the description, then every discussion thread. In a thread you can:

- reply under `<!-- gled:reply -->`
- tick `[x]` to resolve it
- edit your own comments

New comments go under `<!-- gled:new -->`. The full format is in [docs/format.md](docs/format.md).

> [!TIP]
> Group and instance roots mirror the namespace tree, and commands run there apply to every
> project below.

## Commands

| Command | What it does |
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

Global flags: `--json` for machine-readable output, `-C DIR` to run elsewhere (like git),
`--no-input` to never prompt, `-q`/`-v` for less or more on stderr.

### Recipes

```sh
# Find things
gled ls                                              # every resource with its row count
gled mr list --state all --label backend
gled ls jobs --status failed --ref 'release/*' --since 7d
gled ls artifacts --larger-than 50MiB --sort size:desc --columns +expire_at
gled ls mrs --reviewer alice --where 'detailed_merge_status=mergeable'
gled ls pipelines --remote --status running          # live from GitLab, nothing stored

# Act
gled mr approve 12 && gled mr merge 12 --squash
gled ci run --ref main --var DEPLOY=1 && gled job log 345 --follow
gled config set repo.path ~/src/web && gled mr create --push && gled mr checkout 12

# Watch
gled follow --only pipeline,job --mine

# Analyze
gled sql "SELECT author, avg(hours_to_merge) FROM v_merge_requests WHERE state = 'merged' GROUP BY author"
gled report ci --ref main --since 30d

# Clean up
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

<details>
<summary><b>Keys</b></summary>

| Keys | |
|---|---|
| `j` `k` `g` `G` | Move; `g` returns to the live top |
| `1`–`8`, `0`, `@`, `/` | Toggle kinds, show all, only mine, search |
| `Space` + label, `Enter` | Open a job log (or a pipeline's jobs, an MR's details) |
| `r` `x` `a` `u` `M` `c` `R` | Retry, cancel, approve, unapprove, merge, comment, run a pipeline (each asks first) |
| `o` `y` | Open in the browser, copy the URL |
| `Tab`, `[` `]`, `Enter`, `z` | Log panel: focus, switch tabs, fold a section, zoom |
| `p` `t` `b` `?` `q` | Pause, relative times, bell, all keys, quit |
| `d` | Debug pane: requests with status and timing, retries, poll durations, job-log errors |

</details>

Without a terminal, or with `--json`, it prints one line (or JSON object) per event instead:
`gled --json follow --only pipeline,job --for 10m | jq …`. Fetched data is written into the
workspace as it arrives (`--no-write` turns that off). `--websocket` (experimental) adds GitLab's
WebSocket subscriptions, so pipeline and job changes show within seconds.

`follow` gives up on a request after 15 seconds (or `api.timeout`, if lower) and tries it twice,
because the next poll retries anyway. A job log that can't be fetched says why in its tab.

## Safety

> [!IMPORTANT]
> Nothing changes on GitLab without a plan and a confirmation.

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

<details>
<summary><b>Exit codes</b></summary>

| Code | Meaning |
|------|---------|
| 0 | OK |
| 1 | Error |
| 2 | Usage error |
| 3 | Confirmation required (no TTY and no `--yes`) |
| 4 | Partial failure (some operations or projects failed, or items changed remotely) |
| 5 | Blocked by conflicts or invalid files |

</details>

## Built for coding agents

Run `gled --agents` in a workspace. It writes an `AGENTS.md` that teaches Claude Code, Codex and
others how to drive gled safely: the ground rules (`--no-input`, `--json`, `--dry-run`), how to edit
MR and issue files and their discussions, how to query the data, and how to test changes safely.

## Documentation

| | |
|---|---|
| [docs/format.md](docs/format.md) | File format of MRs, issues, wiki pages, labels and milestones |
| [docs/config.md](docs/config.md) | Every config key, its scope and default |
| [docs/schema.md](docs/schema.md) | The SQL views for `gled sql` |
| [docs/adrs](docs/adrs/README.md) | Architecture decisions |
| [CHANGELOG.md](CHANGELOG.md) | Release history (also `gled --changelog`) |

## Development

```sh
make help      # list targets
make setup     # install the development tools (needs rustup and uv)
make build     # release binary in target/release/gled
make install   # install into ~/.cargo/bin (PREFIX=/usr/local for /usr/local/bin)
make run ARGS="status --offline"
make test      # offline test suite
make lint      # rustfmt check + clippy -D warnings
make check     # the full pre-commit gate (scripts/check.py)
make e2e       # end-to-end tests against a throwaway GitLab in Docker
```

The scripts need [uv](https://docs.astral.sh/uv/). Without it, `make install NO_COMPLETIONS=1`
still works.

The workflow is in [AGENTS.md](AGENTS.md), conventions in
[docs/CONVENTIONS.md](docs/CONVENTIONS.md), plans in [docs/plans](docs/plans/README.md), the GitLab
API notes in [docs/specs](docs/specs/), and the performance baseline in
[docs/performance.md](docs/performance.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.
