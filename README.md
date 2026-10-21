# gled — GitLab EDitor

gled mirrors a GitLab project, group or whole instance into a local directory. Its data goes into a
SQLite database for offline analysis. Merge requests, issues, wiki pages, labels and milestones
become editable files, and gled pushes your edits back to the server safely.

> **Status:** early development. See the [roadmap](docs/plans/0001-gled-v1-roadmap.md) for what
> works today and what is planned. `gled --changelog` shows what is in your build.

## Install

Prebuilt binaries for Linux and macOS (x86_64 and aarch64) are attached to every
[GitHub release](https://github.com/hxmn/gled/releases). From source:

```sh
cargo install --git https://github.com/hxmn/gled
```

## Usage

```sh
gled --help              # commands and options
gled --version           # version
gled --changelog         # what changed in this version
gled --full-changelog    # every version
gled --agents            # write AGENTS.md so coding agents know how to drive gled
gled completions zsh     # shell completions
gled auth status         # verify the token (user, scopes, expiry, GitLab version)
echo "$TOKEN" | gled auth login --url https://gitlab.example.com --token-stdin
gled config list --all   # every config key, its value and where it comes from
gled config set fetch.pipelines.since 30d          # in the current workspace
gled config set --global api.concurrency 4         # for all workspaces
```

Config keys are documented in [docs/config.md](docs/config.md).

Set up a workspace:

```sh
gled init                                    # interactive: URL, token, what to mirror
gled init acme --url https://gitlab.example.com --group acme     # a whole group, recursively
echo "$TOKEN" | gled --no-input init api --url https://gitlab.example.com \
    --token-stdin --project acme/api        # scripted
gled doctor                                  # diagnose connectivity, TLS, token problems
```

Fetch data (incremental after the first run):

```sh
gled pull                       # everything: MRs, issues, discussions, wiki, CI, packages, ...
gled pull --only mrs,issues     # just some resource groups
gled pull --full                # refetch everything and detect deletions
```

After a pull, the workspace contains editable files: `mrs/active/<iid>-<slug>.md`,
`issues/open/...`, `wiki/...`, `labels.yaml` and `milestones.yaml`. See
[docs/format.md](docs/format.md) for the format. `gled mr new` and `gled issue new` scaffold new
items.

Review and manage local edits:

```sh
gled status              # M modified, A new, D deleted, C conflict, ! invalid; plus remote changes
gled diff mrs/active/1-add-login-page.md
gled restore mrs/active/1-add-login-page.md    # discard local edits
```

`gled pull` merges remote changes into files you edited. Conflicts are marked in the file, as in
git.

Send edits to GitLab:

```sh
gled push --dry-run                 # the plan only
gled push                           # show the plan, ask, apply
gled push --yes --allow-merge       # non-interactive; merges/deletions need explicit flags
```

glab-like commands:

```sh
gled mr list --state all --label backend    # from the local database
gled mr view 12
gled mr approve 12        # asks first; --yes for scripts
gled mr merge 12 --squash
gled ci run --ref main --var DEPLOY=1
gled job log 345 --follow
gled config set repo.path ~/src/web
gled mr create --push     # from the current branch of repo.path
gled mr checkout 12
```

Analyze offline:

```sh
gled sql "SELECT author, count(*) FROM v_merge_requests WHERE state = 'merged' GROUP BY author"
gled sql --schema                       # documented views (docs/schema.md)
gled report mr-flow --since 30d         # merge and review latency, stale MRs, reviewer load
gled report ci --ref main               # success rate, durations, flaky jobs, slow stages
gled report storage                     # what artifacts and packages cost
```

Clean up storage on GitLab:

```sh
gled remove artifacts --older-than 7d --dry-run    # preview
gled remove artifacts --older-than 7d              # asks before deleting; job logs are kept
gled remove packages --older-than 7d8h --keep-latest 2
```

The core loop: `gled init` → `gled pull` → edit files → `gled status` / `gled diff` →
`gled push` → `gled pull`.

## Exit codes

| Code | Meaning |
|------|---------|
| 0 | OK |
| 1 | Error |
| 2 | Usage error |
| 3 | Confirmation required (no TTY and no `--yes`) |
| 4 | Partial failure |
| 5 | Blocked by conflicts or invalid files |

## Development

Conventions for contributors and coding agents are in [AGENTS.md](AGENTS.md). Architecture
decisions are in [docs/adrs](docs/adrs/README.md), and plans are in [docs/plans](docs/plans/README.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT)
at your option.
