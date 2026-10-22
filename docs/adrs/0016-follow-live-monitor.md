# ADR-0016: `gled follow`, a live activity monitor

- Status: Accepted
- Date: 2026-10-22
- Deciders: hxmn

## Context

The owner wants a live view of what happens in a project, group or instance: MRs, issues,
comments, pushes, pipelines, jobs and deployments, in an htop/nmon/lazygit-style TUI where a few
keys do a lot. It should filter event kinds, jump to job logs through mnemonics, and act on events.

Research (2026-10-22, GitLab master about 19.5) settled the constraints:

- **No push channel for general activity.** GitLab's GraphQL subscriptions over ActionCable
  (`/-/cable`) do accept a PAT (Bearer). They are undocumented and mostly experimental, and they
  cover only CI status (per pipeline/job; per project from 18.6) and single-object MR/issue
  updates. Pushes, comments, new MRs and issues, deployments, and group or instance scope are not
  covered.
- **Events API limits.** `GET /projects/:id/events` and `GET /events?scope=all` (every project the
  token can see) are the activity feeds. There is no group events endpoint. The `after` filter has
  day granularity, so a high-water mark on the event `id` is required.
- **Pipelines and jobs have their own endpoints**, and there is no group-level REST listing:
  pipelines use `updated_after`, jobs are listed per pipeline.
- **Job logs come in bursts.** The REST trace endpoint is polled. Unless someone watches the job in
  a browser, the runner uploads the trace only about every 60 s.

## Decision

### Interaction model: lazygit-style

- **Screen.** One live activity stream, newest first, with a header (scope, transport, request
  budget, clock), a filter chip bar, a context-sensitive footer of key hints, and `?` for a full key
  overlay.
- **Navigation.** Arrows or `j`/`k`, `g`/`G`, PgUp/PgDn.
- **Filters.** Digits `1`–`8` toggle event kinds (MR, Issue, Comment, Pipeline, Job, Push, Deploy,
  Other) and `0` shows all. `@` toggles "mine", `/` searches.
- **Actions on the selected row** are single letters, and every server-changing action goes
  through a confirmation popup.
- **Job jumps.** Each job row shows a stable 2-letter label from home-row keys. `Space` followed by
  the label opens that job's log.
- **Log panel.** Logs open in a bottom split as tabs, with collapsible log sections (failed ones
  expanded), follow mode, search, zoom and resize.

### Actions inside the TUI ("full actions")

- open in browser and copy the URL (OSC 52)
- follow a job's log
- show details
- retry or cancel a job or pipeline
- approve or unapprove an MR
- merge an MR, behind an emphasised confirmation
- comment on an MR or issue, through an input box
- run a pipeline, through a dialog for the ref and variables

Every action is recorded in the oplog and refreshes the item, as the CLI actions do (plan 0012).

### Transport: polling, plus opt-in WebSocket

- **Polling is the backbone.** `--interval` (default `5s`, minimum `2s`) runs a scheduler that
  stays within a request budget and uses the existing adaptive rate limiting.
- **Project scope:** project events, pipelines `updated_after`, the jobs of active or changed
  pipelines, and deployments every 30 s.
- **Group scope:**
  - `GET /events?scope=all`, filtered to the group's project ids. One request covers every project.
  - Group-level MR and issue listings with `updated_after`.
  - Pipelines round-robin over the group's projects, prioritising projects with recent events or
    active pipelines.
- **Instance scope:** `GET /events?scope=all` plus round-robin pipelines. "Instance" means
  everything the token can see.
- **`--websocket` (experimental).** It subscribes, per project (up to 25), to
  `ciPipelineStatusesUpdated(projectId)` and `ciJobProcessed(projectId)` (both take a global ID
  such as `gid://gitlab/Project/1`; verified on 18.11 by introspection and the e2e suite). These
  messages are only *wake-up signals*: they
  trigger an immediate REST fetch of that pipeline or job, so the data path is the same either way.
  Any failure falls back to polling silently.

### Output without a TTY

- One line per event, like `tail -f`. With `--json`, one JSON object per event (NDJSON).
- The same `--only`, `--hide`, `--mine` and `--since` filters apply.
- `--for DURATION` stops the stream.

### Persistence

- Objects that follow fetches (MRs, issues, pipelines, jobs, deployments) are upserted into the
  workspace database: the child workspace's database in group and instance roots.
- A comment event refreshes that item's discussions.
- Files are re-materialized, debounced to at most once every 15 s, and local edits are merged.
- `--no-write` disables all of this.

### Alerts

- A failed pipeline or job shows in red, bumps a failure counter in the header, and rings the
  terminal bell. `b` toggles the bell, and `--no-bell` starts with it off.
- `@` ("mine") shows only events involving the token user: authored or assigned MRs and issues,
  reviews requested, mentions in comments, and pipelines the user triggered.

### Startup

The stream starts with the last hour of activity (`--since 1h`, adjustable) and then continues
live.

## Consequences

- New dependencies: `ratatui` 0.30, `crossterm` 0.29 (`event-stream`), `ansi-to-tui` 8,
  `futures-util`, and `tokio-tungstenite` (rustls) for the opt-in WebSocket.
- Polling costs requests:
  - Project scope: about 3–4 requests per tick, so 36–48 per minute at 5 s.
  - Group scope: stays within the budget through round-robin.
  - The header shows the budget, and the scheduler slows down before GitLab throttles.
- The WebSocket feature depends on an undocumented API and may break on GitLab upgrades. It is
  opt-in, and the fallback is silent.

## Alternatives considered

- **nmon-style letter toggles, or htop-style F-key bars.** Rejected by the owner in favour of
  lazygit-style keys.
- **WebSocket as the primary transport.** Rejected: it covers too few event kinds and is
  undocumented.
- **Webhooks.** Rejected: they need a public endpoint and maintainer rights.
