# ADR-0009: Safety of commands that change the server

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

`push`, `remove`, the MR/CI action commands and wiki, label and milestone deletions all change a
shared GitLab instance. Agents run gled non-interactively. A typo in a file or a duration must not
wipe data.

## Decision

### Common rules for all server-changing commands

- **Plan first.** gled computes and prints a complete plan before making any change.
  - On a TTY it asks once for confirmation.
  - `--yes` skips the prompt.
  - `--dry-run` prints the plan and exits 0.
  - **Without a TTY and without `--yes`, it refuses** (exit code 3, "confirmation required") and
    prints the plan. Exit code 2 is taken by clap for usage errors.
- **Dangerous actions need explicit flags.** Merges (`state: merged`) and deletions (wiki pages,
  labels, milestones) are highlighted in the plan. Non-interactive runs need `--allow-merge` and
  `--allow-delete` in addition to `--yes`. Interactive runs ask again specifically for them.
- **Operation log.** Every executed operation is appended to the `oplog` table: timestamp, command,
  entity, request summary, result. That gives an audit trail, and a partial failure can be
  inspected and re-run.
- **Write permission.** A token without `api` scope fails early with a clear message, before any
  plan is built.

### `gled push`

- The plan shows each document's field diffs, new comments and replies, resolve toggles, own-note
  edits, creations, merges and deletions.
- It warns about:
  - label names that don't exist yet, which GitLab would create silently
  - lines that will run as quick actions
- Order per document: field update → notes → resolves → merge last.

### `gled remove artifacts|packages --older-than <duration>`

- The duration is parsed by `humantime` (`7d`, `7d8h`, `2w`). Zero or a negative value is rejected.
- **Live re-check.** gled always re-lists the candidates from the live server first. Local data is
  only used for the preview in `report storage`.
- **Artifacts.**
  - Deleted per job with `DELETE /projects/:id/jobs/:job_id/artifacts`. Job logs are kept.
  - By default gled keeps the artifacts of the **latest successful pipeline for each ref**, and
    skips artifacts GitLab locks with "keep latest".
  - Filters: `--ref <glob>` and `--job <glob>`.
- **Packages.**
  - Package versions are deleted whole with `DELETE /projects/:id/packages/:id`.
  - `--keep-latest N` (default 1) keeps the newest N versions of each package name.
  - Filters: `--type`, `--name <glob>`.
  - Packages blocked by protection rules (403) are reported and skipped.
- **Preview.** The preview shows the count, total size, the oldest and newest item, and a breakdown
  by ref or job (artifacts) and by package name (packages).
- **Group and instance workspaces.** One combined preview and one confirmation for all descendant
  projects.

### Testing

Destructive code paths are tested against wiremock and the throwaway Docker GitLab only
(ADR-0011). Agents never run `push` or `remove` against a real instance unless the owner asks
explicitly.

## Consequences

- A little more typing in scripts (`--yes`), but accidental mass changes are very unlikely.

## Alternatives considered

- Dry-run by default, `--execute` to act. Rejected as unnecessary friction, given the confirmation
  prompt.
- Act immediately, with `--dry-run` as opt-in. Rejected as too risky.
