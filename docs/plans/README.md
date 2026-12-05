# Plans

Every task gets a plan before any code is written (see `AGENTS.md` → Workflow). Plans are numbered
`NNNN-<slug>.md` and never renumbered.

| Plan | Title | Status |
|------|-------|--------|
| [0001](0001-gled-v1-roadmap.md) | gled v1 roadmap (milestones M0–M11) | Approved |
| [0002](0002-m0-bootstrap.md) | M0: bootstrap and meta flags | Done |
| [0003](0003-m1-workspace-store-config.md) | M1: workspace, store, config | Done |
| [0004](0004-m2-credentials-api.md) | M2: credentials and API foundation | Done |
| [0005](0005-m3-init-doctor.md) | M3: `gled init` and `gled doctor` | Done |
| [0006](0006-m4-pull-engine.md) | M4: pull engine | Done |
| [0007](0007-m5-documents.md) | M5: documents, render and parse | Done |
| [0008](0008-m6-status-merge.md) | M6: status, diff, restore, merge on pull | Done |
| [0009](0009-m7-push.md) | M7: push | Done |
| [0010](0010-m8-remove.md) | M8: remove stale artifacts and packages | Done |
| [0011](0011-m9-analysis.md) | M9: analysis (sql, reports) | Done |
| [0012](0012-m10-glab-commands.md) | M10: glab-like commands | Done |
| [0013](0013-m11-hardening.md) | M11: hardening and v1 readiness | Done |
| [0014](0014-makefile.md) | Makefile for development tasks | Done |
| [0015](0015-follow.md) | `gled follow`, the live activity monitor | Done |
| [0016](0016-list.md) | `gled list` / `gled ls` | Done |
| [0017](0017-remove-progress.md) | Progress output for `gled remove` | Done |
| [0018](0018-faster-package-sizing.md) | Faster package sizing in `gled remove packages` | Done |
| [0019](0019-remove-packages-all-and-ref.md) | `gled remove packages --all` and `--ref` | Done |
| [0020](0020-pull-progress.md) | Live progress for `gled pull` | Done |
| [0021](0021-remove-pending-and-missing.md) | `remove packages --all` survives packages GitLab is purging | Done |
| [0022](0022-follow-macos-dev-tty.md) | `gled follow` panics on macOS with "reader source not set" | Done |
| [0023](0023-follow-debug-and-log-timeouts.md) | `gled follow` debug pane and stricter job-log timeouts | Done |
| [0024](0024-follow-bounded-dbs.md) | `gled follow` runs out of file descriptors in large workspaces | Done |
| [0025](0025-follow-time-order.md) | `gled follow` shows old events above new ones | Done |

## Template

```markdown
# Plan NNNN: <title>

- Status: Draft | Approved | In progress | Done
- Milestone: M<n> (from plan 0001), or "ad hoc"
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
