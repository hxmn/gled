# Plan 0020: live progress for `gled pull`

- Status: Done (0.19.0, 2026-11-30)
- Milestone: ad hoc (feature)
- Target version: 0.19.0
- Related ADRs: ADR-0006 (data model), ADR-0011 (tests)

## Goal

`gled pull` in a project workspace showed one spinner whose text stopped changing almost at once:
every resource group starts concurrently and announced itself as it started, so the last name to
start stuck, while MRs, issues and CI kept working for minutes. Pull now shows what is going on:

- In a project: a bar of resource groups done/total, and the running groups with live counts,
  e.g. `[=====>    ] 9/15 mrs 120/450 · issues listing 300 · ci 30/200`.
- In a group or instance root: the root's own phases, then a bar of projects done/total and what
  each running project is doing.

## Key decisions

None needing the owner: stderr-only, shown only on a terminal without `--json`/`-q`, like the
`remove` progress (plan 0017). Not part of any JSON or file contract.

## Design

- `src/sync/mod.rs`: `Progress` becomes `Arc<dyn Fn(&str, Step<'_>)>` with
  `Step::{Phase, Start, Listed, Advance, Done, Projects, ProjectDone}`. `Ctx::step` replaces `say`.
- `src/sync/groups.rs`: `Start`/`Done` around every group; `listing()` emits `Listed` per page for
  MRs, issues and pipelines; `for_each_concurrent` takes a tick callback that emits `Advance`
  (discussions, pipelines); package files emit `Advance`.
- `src/sync/root.rs`: `Phase` for the root's own steps, `Projects(n)` before the children.
- `src/cli/pull.rs`: `PullView` keeps the state behind a mutex and redraws one indicatif bar.
- `src/cli/progress.rs`: the pull template.

## Tests

- Unit (`cli/pull.rs`): `PullView` rendering for project and root pulls from event sequences.
- Integration (`tests/cli_pull.rs`, wiremock): a pull's events, recorded through the library,
  start and finish every group once, with `Advance` reaching its total.
- Manual under a pseudo-terminal (`script -qefc`) against the fixture GitLab with delayed
  discussion and job responses: `[====>   ] 11/14 groups gled-e2e/web: issues 0/3 · ci 4/7 · …`.
- Manual under a pseudo-terminal against the e2e GitLab 18.11 with a group workspace:
  `pulling group data`, `listing projects`, then `[====>   ] 1/2 projects gled-e2e/web: ci 23/57 ·
  issues 16/19`.
- e2e suite (9 tests) passes.

## Acceptance criteria

- [x] A project pull shows groups done/total and live counts of the running groups.
- [x] A root pull shows its phases and projects done/total.
- [x] `-q`, `--json` and non-TTY show nothing.
- [x] `scripts/check.sh` passes.
