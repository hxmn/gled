# AGENTS.md: working on gled

This file is for coding agents (Codex, Claude Code, others) and for humans who develop **gled
itself**. It is not the `AGENTS.md` that `gled --agents` writes into a user's workspace. That one
comes from `templates/AGENTS.md.tmpl`.

## What gled is

gled (GitLab EDitor) is a Rust CLI:

- It mirrors a GitLab project, group or instance into a local workspace, with a SQLite DB in
  `.gled/` plus editable markdown and YAML files, for offline analysis.
- It pushes local edits of MRs, issues, wiki pages, labels and milestones back to the server.
- It adds glab-like actions and analysis reports.

## Where things are

| Path | What |
|------|------|
| `docs/plans/PLAN-0001-gled-v1-roadmap.md` | **The roadmap and current task list.** Milestones M0–M11, with a progress tracker in §6 |
| `docs/CONVENTIONS.md` | **Binding rules** for names, comments, commits, the Makefile and where files go. Read them first |
| `docs/TERMS.md` | The words used in the code and docs. Add a term before using it |
| `docs/plans/` | One plan per task (`PLAN-NNNN-<slug>.md`, template in `docs/plans/README.md`) |
| `docs/adrs/` | Binding architecture decisions (index and template in `docs/adrs/README.md`) |
| `docs/scenarios/` | What each e2e test covers |
| `docs/backlog/` | Tasks found along the way and not done yet |
| `docs/specs/SPEC-0001-gitlab-api.md` | A map of the GitLab REST endpoints gled uses. The official docs win |
| `docs/format.md`, `docs/config.md`, `docs/schema.md` | User-facing specs: file format, config keys, SQL views (written in M5, M1 and M9) |
| `src/` | Code (module layout in PLAN-0001 §3.1) |
| `templates/AGENTS.md.tmpl` | Content written by `gled --agents` |
| `tests/`, `tests/fixtures/gitlab/` | Integration tests and captured API fixtures |
| `scripts/e2e-gitlab.py` | Throwaway GitLab CE 18.x container for e2e tests |

## Current task

Implement PLAN-0001, one milestone at a time, in order. The next milestone is the first unchecked
box in §6 of `docs/plans/PLAN-0001-gled-v1-roadmap.md`. Read every ADR before starting a milestone.

## Workflow (mandatory for every task)

1. **Orient.** Read `docs/CONVENTIONS.md`, `docs/adrs/README.md`, the relevant ADRs, and the roadmap section for the task.
2. **Plan first.** Before writing any code, write `docs/plans/PLAN-NNNN-<slug>.md` from the template:
   the next free number, status `In progress`, and the modules, types, endpoints (with doc links),
   steps, tests and acceptance criteria. Add it to the `docs/plans/README.md` index.
3. **Ask about key decisions.** If the task needs a decision that no accepted ADR covers and that
   matters (it changes the user-visible behaviour, the file format, the DB contract, security, or
   is hard to reverse), **stop and ask the owner** before coding, even in autonomous mode. Record
   the answer as a new ADR. Small, reversible implementation details need no ask: pick one and
   note it in the plan.
4. **Consult the official GitLab docs.** Before implementing or changing an endpoint, read its page
   on docs.gitlab.com. Put the URL in the endpoint function's doc comment. If real behaviour differs
   from `docs/specs/SPEC-0001-gitlab-api.md`, fix that file.
5. **Implement with tests** (ADR-0011): unit, property, snapshot and wiremock integration tests as
   appropriate. Bugs get a regression test first.
6. **Verify.** `make check` must pass. It runs these at the same time and reports every failure:
   ```sh
   cargo fmt --all --check
   cargo clippy --all-targets --all-features -- -D warnings
   cargo test --all-features
   cargo deny check
   scripts/crate-age.py --lock
   ```
   Run the e2e suite as well when the change touches the API, sync or push and Docker is available:
   ```sh
   make e2e-all    # starts the container when needed; seeding and the runner are automatic
   make e2e-stop   # the container uses ~3 GB RAM; stop it when done
   ```
7. **Bump the version and changelog** (ADR-0010).
   - Every change that users can see bumps `version` in `Cargo.toml` and adds a
     `## [X.Y.Z] - YYYY-MM-DD` section to `CHANGELOG.md` (Keep a Changelog: Added, Changed, Fixed,
     Removed, Security).
   - Before 1.0: a feature or breaking change bumps MINOR; a fix bumps PATCH.
   - Changes to docs, tests or CI alone don't bump.
   - The `changelog_has_current_version` test enforces this.
8. **Update the user-facing docs** in the same change: `templates/AGENTS.md.tmpl` (whenever
   commands or flags change), `README.md`, and `docs/format.md`, `docs/config.md` and
   `docs/schema.md` when relevant.
9. **Commit and push.** Commit on `main`, one logical change per commit, gated as
   `make check && git commit …`. **Push to `origin main`** after each milestone and when the work is
   done. Each push runs CI, and a version bump also triggers a release. Messages follow
   [Conventional Commits](https://www.conventionalcommits.org/). The type and scope describe the
   actual change, not the plan or milestone that produced it: never `feat(m3): …`. Use a scope
   such as `cli`, `config`, `auth`, `api`, `init`, `pull`, `files`, `merge`, `push`, `remove`,
   `report` or `mr`, and append the new version when it was bumped. For example:
   `feat(init): gled init for groups and instances (v0.4.0)`, `fix(pull): keep watermark on
   partial failure (v0.5.1)`, `docs: …`, `chore: …`.
10. **Close out.** Put tasks you found but did not do in `docs/backlog/`. Set the plan's status to `Done`, tick the milestone in the roadmap tracker, and
    write a short summary for the owner: what changed, how it was verified, and anything skipped
    or worth following up.

## Code conventions

- **Names and comments** follow `docs/CONVENTIONS.md`. A comment needs an ADR: add an entry to ADR-0021 for a small decision.
- **Language and layout.** Rust stable, edition 2024. One package (`gled`) with a library and a
  binary. Modules as in PLAN-0001 §3.1.
- **Errors.**
  - `thiserror` enums in library modules, `anyhow` only in `main.rs` and `cli/`.
  - No `unwrap()` or `expect()` outside tests, except for invariants that are provably impossible
    to violate. The `expect` message says why.
  - User-facing errors say what happened and what to do next.
- **Output.**
  - Library code never prints. All output goes through `output/`, which handles human output vs
    `--json` and colour (honour `NO_COLOR`).
  - Every command that prints data supports `--json`, and its JSON shape is snapshot-tested.
- **Logging.** `tracing` with `-v`/`-vv` and `GLED_LOG`. Never log tokens, and run request logging
  through the redaction layer.
- **Async.**
  - tokio for network code. SQLite work goes through `spawn_blocking`.
  - Don't hold a DB connection across `.await`.
  - Requests in flight are bounded by the shared per-host semaphore.
- **Config.** Every new key goes into the registry (type, default, scope, docs) and
  `docs/config.md`. A test checks that the two agree.
- **DB.**
  - Schema changes are new forward-only migration files. Never edit a migration that has been
    released.
  - Entity tables keep the `raw` JSON.
  - The `v_*` views are a public contract: change them only additively, or with a breaking-change
    changelog entry.
- **Prompts.** Every prompt has a matching flag. `--no-input` must never block.
- **Server-changing commands** follow ADR-0009: plan → confirm → `--yes`, `--dry-run`, refuse
  without a TTY, explicit flags for merges and deletions, and an `oplog` entry.
- **Dependencies** follow ADR-0013: no crate release younger than 14 days (except security fixes),
  `cargo deny check` passes, and adding a significant dependency needs an ADR.

## Editing pitfalls

- When you change files with scripts (sed, Python), verify that every replacement matched, for
  example by asserting the old text is present. rustfmt reflows long lines, so a pattern copied
  from an earlier version of a file can silently miss.
- Never pipe `make check` into another command before `&&`: the pipe hides its exit status.

## Safety rules for agents

- Never run `gled push`, `gled remove`, MR or CI actions, or any other server-changing call against
  a real GitLab instance. Only the local e2e container is allowed, unless the owner asks
  explicitly in that session.
- Never print, log, commit or paste tokens. Scrub fixtures captured by `scripts/e2e-gitlab.py
  capture` (tokens, emails, avatar URLs) before committing them.
- Don't commit anything under `.gled/`, and don't commit test workspaces.
- Push only to `origin main`, and only after `make check` passes. Never force-push or rewrite
  pushed history (no amending pushed commits) unless the owner explicitly asks for it. Don't open
  PRs unless the owner asks.

## Useful commands

`make help` lists the targets. The most used are `setup`, `build`, `format`, `lint`, `test`,
`check`, `e2e`, `run ARGS=…`, `install` (also installs shell completions for `$SHELL`) and `docs`.

```sh
cargo run -- --help                    # CLI help
cargo run -- --changelog               # changelog for the current version
cargo test changelog                   # changelog guard
cargo insta review                     # review snapshot changes (cargo-insta)
scripts/e2e-gitlab.py up|token|seed|capture|runner|wait-pipelines|status|stop|down
scripts/crate-age.py <crate>...        # newest releases + the pick that satisfies the 14-day rule
```
