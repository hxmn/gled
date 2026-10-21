# Plan 0013: M11 — Hardening and v1 readiness

- Status: Done
- Milestone: M11 (plan 0001)
- Target version: 0.12.0
- Related ADRs: ADR-0005, ADR-0009, ADR-0010, ADR-0011, ADR-0012

## Goal

Make gled ready to be tested in other environments:

- finished agent guide (`gled --agents`) and README
- adaptive rate limiting
- reviewed error messages
- help output ordered by workflow
- a measured performance baseline
- a release build verified locally

Whether this becomes 1.0.0 is the owner's call.

## Key decisions

Covered by existing ADRs. Implementation details picked here:

- **Adaptive throttling (ADR-0005).**
  - After each response, the client reads `RateLimit-Remaining`, `RateLimit-Limit` and
    `RateLimit-Reset`.
  - When the remaining budget is under 10% of the limit, the next request on that client waits
    `(reset − now) / max(remaining, 1)` seconds, at most 10 s. When it is 0, the client waits until
    the reset, at most 60 s.
  - All clones of a client share this state, so parallel pulls slow down together.
- **Help order.** Commands appear in workflow order: init, pull, status, diff, restore, push, mr,
  issue, pipeline, ci, job, sql, report, remove, auth, config, doctor, completions.
- **Error review.** Common failures must name the cause and the next step:
  - outside a workspace
  - unknown host or DNS failure
  - TLS failure
  - 401, 403 and 404
  - an unsupported GitLab version
  - a read-only token
  - a missing `repo.path`

  Spot-check each one by hand and add a test for every one not already covered.
- **Release.** The release workflow cannot be exercised without pushing to GitHub, and agents
  must never push. Instead, `cargo build --release --locked` is verified locally, the workflow is
  linted with actionlint, and the owner verifies the first real release after pushing.
- **Performance baseline.** Request counts and timings of an initial pull and an incremental pull
  of the e2e project are recorded in `docs/reference/performance.md`. The numbers come from
  `last-pull.json`.

## Steps

1. Adaptive throttling in `api::Client`, with a wiremock test (`RateLimit-Remaining: 0` plus a
   reset in about 1 s delays the next request).
2. Reorder the `Command` enum.
3. Spot-check the error messages and fix wording; add tests for any gaps.
4. Rewrite `templates/AGENTS.md.tmpl` (complete command reference, file-format cheat sheet, safe
   testing recipe) and `README.md` (user guide).
5. Write `docs/reference/performance.md`.
6. Run the full check suite, the e2e suite, the release build and actionlint.

## Acceptance criteria

- [x] `scripts/check.sh` and the e2e suite pass. `gled doctor` is clean on the container.
- [x] `gled --agents` produces a complete guide, and README covers every command.
- [x] Version 0.12.0, with a changelog entry.
