# Plans

Every task gets a plan before any code is written (see `AGENTS.md` → Workflow). Plans are numbered
`PLAN-NNNN-<slug>.md` and never renumbered.

| Plan | Title | Status |
|------|-------|--------|
| [PLAN-0001](PLAN-0001-gled-v1-roadmap.md) | gled v1 roadmap (milestones M0–M11) | Approved |
| [PLAN-0002](PLAN-0002-m0-bootstrap.md) | M0: bootstrap and meta flags | Done |
| [PLAN-0003](PLAN-0003-m1-workspace-store-config.md) | M1: workspace, store, config | Done |
| [PLAN-0004](PLAN-0004-m2-credentials-api.md) | M2: credentials and API foundation | Done |
| [PLAN-0005](PLAN-0005-m3-init-doctor.md) | M3: `gled init` and `gled doctor` | Done |
| [PLAN-0006](PLAN-0006-m4-pull-engine.md) | M4: pull engine | Done |
| [PLAN-0007](PLAN-0007-m5-documents.md) | M5: documents, render and parse | Done |
| [PLAN-0008](PLAN-0008-m6-status-merge.md) | M6: status, diff, restore, merge on pull | Done |
| [PLAN-0009](PLAN-0009-m7-push.md) | M7: push | Done |
| [PLAN-0010](PLAN-0010-m8-remove.md) | M8: remove stale artifacts and packages | Done |
| [PLAN-0011](PLAN-0011-m9-analysis.md) | M9: analysis (sql, reports) | Done |
| [PLAN-0012](PLAN-0012-m10-glab-commands.md) | M10: glab-like commands | Done |
| [PLAN-0013](PLAN-0013-m11-hardening.md) | M11: hardening and v1 readiness | Done |
| [PLAN-0014](PLAN-0014-makefile.md) | Makefile for development tasks | Done |
| [PLAN-0015](PLAN-0015-follow.md) | `gled follow`, the live activity monitor | Done |
| [PLAN-0016](PLAN-0016-list.md) | `gled list` / `gled ls` | Done |
| [PLAN-0017](PLAN-0017-remove-progress.md) | Progress output for `gled remove` | Done |
| [PLAN-0018](PLAN-0018-faster-package-sizing.md) | Faster package sizing in `gled remove packages` | Done |
| [PLAN-0019](PLAN-0019-remove-packages-all-and-ref.md) | `gled remove packages --all` and `--ref` | Done |
| [PLAN-0020](PLAN-0020-pull-progress.md) | Live progress for `gled pull` | Done |
| [PLAN-0021](PLAN-0021-remove-pending-and-missing.md) | `remove packages --all` survives packages GitLab is purging | Done |
| [PLAN-0022](PLAN-0022-follow-macos-dev-tty.md) | `gled follow` panics on macOS with "reader source not set" | Done |
| [PLAN-0023](PLAN-0023-follow-debug-and-log-timeouts.md) | `gled follow` debug pane and stricter job-log timeouts | Done |
| [PLAN-0024](PLAN-0024-follow-bounded-dbs.md) | `gled follow` runs out of file descriptors in large workspaces | Done |
| [PLAN-0025](PLAN-0025-follow-time-order.md) | `gled follow` shows old events above new ones | Done |
| [PLAN-0026](PLAN-0026-engineering-conventions.md) | Adopt the engineering conventions | In progress |

## Template

```markdown
# PLAN-NNNN: <title>

- Status: Draft | Approved | In progress | Done
- Milestone: M<n> (from PLAN-0001), or "ad hoc"
- Target version: X.Y.Z
- Related ADRs: ADR-NNNN, …

## Goal
<One paragraph: what changes for the user.>

## Key decisions
<Decisions this task needs. Either "covered by ADR-NNNN", or the question asked of the owner and
the answer (and the new ADR written for it).>

## Design
<Modules and files touched, types and functions, data and schema changes, API endpoints (with doc
links).>

## Steps
1. …

## Tests
<What proves it works: unit, property, snapshot, integration (wiremock), e2e.>

## Acceptance criteria
- [ ] …

## Out of scope
```
