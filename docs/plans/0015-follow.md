# Plan 0015: `gled follow`, the live activity monitor

- Status: Done (0.13.0–0.15.0, 2026-10-22)
- Milestone: ad hoc (feature)
- Target versions: 0.13.0 (engine and line/NDJSON output), 0.14.0 (TUI), 0.15.0 (opt-in WebSocket)
- Related ADRs: ADR-0016 (design decisions), ADR-0009 (confirmations), ADR-0015 (discussions)

## Goal

`gled follow` watches the current workspace live: a project, a group (all child projects) or the
instance. On a terminal it opens a fast keyboard-driven TUI. Without a terminal it streams lines,
or NDJSON with `--json`.

## The screen

```
 gled follow · acme (group, 12 projects) · gitlab.example.com       ● live 5s   412/2000   14:02:31
 1●MR  2●Issue  3●Comment  4●Pipeline  5●Job  6●Push  7●Deploy  8○Other   @mine   /fail        ✗ 3
┌ Activity ─────────────────────────────────────────────────────────────────────── 342 · ⇡ live ┐
│ 14:02:29  ✗ job       web    test:unit #9123 failed · main · 2m13s · alice               [ad] │
│ 14:02:20  ◐ pipeline  web    #812 running · feat/login · 4/9 jobs · alice                     │
│ 14:02:11  ▶ job       web    build #9124 running · feat/login · 0m41s                    [as] │
│ 14:01:58  » comment   api    !45 bob: Should this be async?                                   │
│▌14:01:40  ✓ MR        api    !44 merged by carol into main                                    │
│ 14:01:02  ↑ push      web    alice pushed 3 commits to feat/login: "Add login form"           │
│ 14:00:33  ● issue     docs   #77 opened by dave: Broken link on install page                  │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
┌ [test:unit ✗ 2m13s]  [build ▶ 0m41s] ──────────────────────────────────────── ⇣ follow · 1/2 ┐
│ ▸ prepare_executor                                                                     0:02 │
│ ▸ get_sources                                                                          0:03 │
│ ▾ step_script                                                                          2:08 │
│   $ cargo test                                                                              │
│   test login::rejects_bad_password ... FAILED                                               │
│   error: test failed, to rerun pass `--lib`                                                 │
└──────────────────────────────────────────────────────────────────────────────────────────────┘
 ␣ jump  ⏎ open  o browser  r retry  x cancel  a approve  M merge  c comment  R run  1-8 filter  ? help
```

**Rows.**
- Each row shows: time, a status glyph and kind, the project (hidden in project scope), the
  reference, a summary, the actor, and a jump label for jobs.
- Colours: failed red, success green, running and pending yellow, MR magenta, issue blue, comment
  cyan, push dim, deploy and other default.
- A job or pipeline keeps **one row that updates in place** and moves to the top on each change.
  An MR or issue gets one row per discrete event (opened, merged, closed, approved, comment).

**Stream position.** The stream follows the newest event (`⇡ live`) until you scroll away. While
scrolled away it shows `⇡ 5 new · g to follow`.

**Without colour.** `NO_COLOR` gives a monochrome theme: bold for failures, reverse video for the
selection. A non-UTF-8 locale (or `--ascii`) switches glyphs and borders to ASCII: `x` failed, `+` ok,
`>` running, `.` pending, `-` canceled, and `+-|` borders.

## Keymap

**Stream** (has focus by default):

| Key | Action |
|-----|--------|
| `↑↓` / `j k` | Move the selection |
| `PgUp PgDn` | Page |
| `g` / `Home` | Top: newest, live follow |
| `G` / `End` | Bottom |
| `1`–`8` | Toggle MR, Issue, Comment, Pipeline, Job, Push, Deploy, Other |
| `0` | Show all kinds |
| `@` | Only events involving me |
| `/` | Search (incremental; matches summary, project, actor and ref). `Esc` clears it |
| `␣` + label | Open the log of the job with that label. Labels highlight while you type, and `Esc` cancels |
| `⏎` | Open: a job's log tab; for a pipeline, a popup listing its jobs with labels; for an MR or issue, a details popup (state, labels, reviewers, last comments) |
| `o` | Open in browser |
| `y` | Copy the URL (OSC 52) |
| `r` | Retry the job or pipeline (asks first) |
| `x` | Cancel the job or pipeline (asks first) |
| `a` / `u` | Approve / unapprove the MR (asks first) |
| `M` | Merge the MR (emphasised confirmation; squash and delete-branch toggles in the dialog) |
| `c` | Comment on the MR or issue: input box, `⏎` sends, `Esc` aborts |
| `R` | Run a pipeline: dialog with the ref (default: the selected row's ref or the default branch) and `K=V` variables |
| `p` | Pause or resume the display. Polling continues and shows `⏸ 12 new` |
| `t` | Absolute / relative times |
| `b` | Bell on or off |
| `L` | Show or hide the log panel |
| `Tab` | Move focus to the log panel |
| `?` | Help overlay |
| `q` | Quit (`Esc` closes popups first) |

**Log panel:**

| Key | Action |
|-----|--------|
| `↑↓` / `j k`, `PgUp PgDn`, `g G` | Scroll. `G` resumes follow |
| `f` | Follow on or off |
| `[` `]` | Previous / next tab |
| `x` | Close the tab |
| `⏎` / `␣` | Fold or unfold the section under the cursor |
| `e` / `E` | Expand / collapse all |
| `s` | Show or hide runner timestamps |
| `/`, `n` / `N` | Search in the log; next / previous match |
| `z` | Zoom to full screen |
| `+` / `-` | Resize the split |
| `r` | Retry this job |
| `Tab` | Back to the stream |

**Popups:** `y`/`⏎` confirms and `n`/`Esc` cancels. The merge dialog needs `y` and shows the
target branch and SHA.

**Jump labels.**
- Labels are drawn from `a s d f g h j k l` combinations, two letters each: `aa`, `as`, `ad`, …
- A job keeps its label for the whole session, and labels of dropped rows are recycled.
- Pipeline rows have labels too, opening the pipeline popup, so `␣` works for both.

## Data engine

```
            ┌──────────── scheduler (interval, budget) ────────────┐
 sources:   │ events feed · pipelines · active jobs · deployments  │──▶ normalizer ──▶ Msg::Events ──▶ UI / line printer
            │ group MRs/issues (group scope) · job traces (open)   │         │
            └────────────▲──────────────────────────▲──────────────┘         └──▶ persistence (DB upsert, debounced files)
                         │ wake-ups (--websocket)    │ actions (retry, merge, comment, …)
```

- **Event ids.** The normalizer turns API objects into `FollowEvent` values
  `{key, at, kind, state, project, reference, summary, actor, url, job_id?, pipeline_id?,
  involves_me}`. The key is `ev:<id>` for feed events, `pipeline:<id>` and `job:<id>` for CI rows
  (updated in place), and `deploy:<id>`.
- **Feed.** Events `sort=desc`, paged until reaching the `id` high-water mark. The first pass
  covers `--since` (default 1h) and is capped at 5 pages.
- **Pipelines.** `updated_after = last tick − 30 s` (inclusive overlap, deduplicated by `(id,
  status)`). Changed or active pipelines get their jobs fetched.
- **Budget.**
  - The scheduler aims at about 30% of `RateLimit-Limit`, or 600/min when unknown.
  - Group round-robin size is `max(1, budget_per_tick − fixed requests)`.
  - The header shows `observed/limit`. The existing throttling slows things down when the budget
    runs low.
- **Job log tabs.**
  - The trace is polled every 3 s while the job runs, re-downloaded in full, and only the new part
    appended. On 19.0+ the undocumented `byte_offset` parameter is not used yet.
  - Polling stops when the job ends, after one final fetch.
  - A dim hint explains that logs arrive in bursts unless the job is open in a browser.
- **Log parsing.**
  - Runner timestamp prefixes are stripped into a gutter.
  - `+` continuation lines are joined, and only the text after the last `\r` on a line is kept.
  - `section_start`/`section_end` markers become foldable headers with durations.
  - The text is converted with `ansi-to-tui`, once per chunk and cached.
- **Persistence (default on).**
  - Fetched MRs, issues, pipelines, jobs and deployments are upserted with the existing `data::`
    functions into the right workspace DB.
  - A comment event refreshes that item's discussions (`actions::refresh_item`).
  - `files::materialize` is debounced to at most once every 15 s.
  - `--no-write` disables it.

## CLI

```
gled follow [--interval 5s] [--since 1h] [--only KINDS | --hide KINDS] [--mine] [--websocket]
            [--no-write] [--no-bell] [--ascii] [--for DURATION] [--json]
```

- `KINDS` is a comma list of `mr, issue, comment, pipeline, job, push, deploy, other`.
- The command runs in project, group or instance workspaces.
- Without a TTY, or with `--json`, it streams lines or NDJSON and never opens the TUI.
- **Line format:**
  `14:02:29 job ✗ web #9123 test:unit failed (main, 2m13s) https://…`
- **NDJSON:** one object per event, with the fields of `FollowEvent`.
- `--for` stops after the duration; `Ctrl-C` stops cleanly.

## Code layout

- `src/follow/mod.rs`: `FollowEvent`, `Kind`, `State`, `Filters`, `Scope`.
- `src/follow/engine.rs`: scheduler, sources, normalizer, persistence.
- `src/follow/joblog.rs`: trace parsing into sections and lines, and tab state.
- `src/follow/plain.rs`: line and NDJSON output.
- `src/follow/ws.rs`: opt-in ActionCable client.
- `src/follow/tui/{app.rs,ui.rs,theme.rs,labels.rs}`: TEA app state and key handling (including
  popups), rendering, theme, jump labels. Actions run in the engine (`engine::ActionReq`), which
  writes the oplog and refreshes the item.
- `src/cli/follow.rs`: flags and the TTY/non-TTY decision.

## Steps and commits

1. **0.13.0:** the event model, normalizer, engine (all three scopes), persistence, line and
   NDJSON output, `--only`/`--hide`/`--mine`/`--since`/`--for`/`--interval`/`--no-write`.
2. **0.14.0:** the TUI:
   - stream, chips, search, mine, pause
   - labels and jumps
   - log panel with tabs, sections, search, zoom and resize
   - popups (details, pipeline jobs, confirm, comment, run pipeline)
   - actions, the help overlay, bell, theme, NO_COLOR and ASCII
3. **0.15.0:** `--websocket` wake-ups (ActionCable GraphQL subscriptions), falling back silently.

## Tests

- **Unit tests:**
  - normalizer (each event type taken from the captured fixtures, plus pipeline and job
    transitions)
  - "mine" matching and filters
  - label allocation
  - log parser (sections, timestamps, `+` continuations, `\r`)
  - budget arithmetic
- **TUI:** `TestBackend` with insta snapshots of the main screen, the log split, the help overlay
  and the confirm dialog. Key-handling tests call `on_key` directly: filters, search, jump labels,
  focus and the popup flow.
- **Integration (wiremock):**
  - `follow --json --for 3s` emits the backlog, then new events appearing in later polls.
  - Persistence writes to the DB; `--no-write` does not.
  - A group root merges child projects.
- **E2E:** `follow --json --for 60s`, run while `ci run` starts a pipeline, sees the pipeline and
  job events reach `success`.

## Acceptance criteria

- [x] `scripts/check.sh` and the e2e suite pass. The snapshots are reviewed.
- [x] The TUI is usable at 80×24 (the log panel collapses to the stream only below 20 rows).
- [x] Every server-changing key asks first and is logged in the oplog.
- [x] Docs updated: README, AGENTS template, changelog.

## Outcome

- The runner's timestamped trace format breaks lines after `\r`: section markers end in `\r\n`
  and the header follows as a `+` continuation line. The parser joins continuations before
  stripping `\r` (`joblog::tests::runner_timestamped_sections`).
- `--websocket` wake-ups are verified by `e2e::follow_websocket_wakes_up`: with `--interval 60s`
  the finished pipeline shows within seconds, and without the flag it does not show within 45 s.
