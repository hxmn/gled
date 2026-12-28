# PLAN-0009: M7 — Push

- Status: Done
- Milestone: M7 (PLAN-0001)
- Target version: 0.8.0
- Related ADRs: ADR-0007, ADR-0008, ADR-0009, ADR-0015

## Goal

`gled push [PATH…]` turns local edits into GitLab API calls:

- MR and issue fields, comments, replies, edits of your own comments, resolve and unresolve
- merges, via `state: merged`
- new MRs and issues from `new/` files
- wiki page create, update and delete
- `labels.yaml` and `milestones.yaml` create, update and delete

It shows a plan first and asks for confirmation (ADR-0009). Afterwards it refreshes the affected
items so files and base match the server.

## Key decisions

Covered by ADR-0008 and ADR-0009. Implementation details picked here:

- **Freshness check before writing.**
  - MR or issue: re-GET the item and compare `updated_at` with the base `meta.updated_at`.
  - When the doc has note-level operations (edit, resolve), the discussions are re-fetched too, and
    every affected note must still match the base (ADR-0015: comments do not bump `updated_at`).
  - Wiki page: re-GET it and compare the content with the base.
  - Labels and milestones: re-list them and compare the touched entries with the base.
  - A stale doc is skipped: "changed on GitLab since your last pull; run `gled pull`". The rest
    continues.
- **Operation order per doc:** field update (one PUT) → note edits → replies → new comments →
  resolves → merge.
- **Field mapping.**

  | File field | API parameter |
  |------------|---------------|
  | `title` / `draft` | `title`, with the `Draft: ` prefix when `draft: true` |
  | `labels` | `add_labels` / `remove_labels` |
  | `assignees` / `reviewers` | `assignee_ids` / `reviewer_ids`: the full list, as ids |
  | `milestone` | `milestone_id`: project milestone first, then group; `0` unassigns |
  | `state` | `state_event` `close` or `reopen`; `merged` becomes a merge operation |

  - **Users.** Usernames resolve through the users table, falling back to
    `GET /users?username=`.
  - **Merged MRs.** A merged MR cannot change state; such a plan is blocked.
- **Validation (blocks the doc):**
  - parse errors, conflicts or markers
  - unknown usernames or milestones
  - more than one assignee on GitLab CE
  - `merged` for an issue
  - reopening a merged MR
  - resolving an issue thread (the API supports resolve only for MRs)
  - `source_branch` missing in a new MR
- **Warnings (do not block):**
  - labels that do not exist yet, which GitLab will create
  - edits to other people's notes (skipped)
  - meta edits (ignored)
  - `/quick action` lines (`push.quick_actions=warn`; `block` turns them into a block)
- **Confirmation (ADR-0009).**
  - The plan is printed (or emitted as `--json`).
  - `--dry-run` stops there.
  - Without `--yes`: on a TTY, one confirmation, plus a second for merges and deletions. Without a
    TTY, exit 3.
  - With `--yes`: merges also need `--allow-merge` and deletions need `--allow-delete`. Otherwise
    exit 3.
- **Write access.** A token without the `api` scope fails before any plan runs, based on
  `/personal_access_tokens/self` (unknown scopes are allowed through).
- **After pushing, rebuild each doc from fresh server data.** Then put back whatever did not go
  through:
  - local field values, if the field update failed
  - replies, new comments, note edits and resolve toggles that failed
  - `state: merged`, if the merge failed

  The file is rewritten, and the index base becomes the new remote state. The index hash is the
  hash of the pure remote render, so anything left over still shows as a local change. A re-run
  therefore never duplicates a posted comment.
- **New files.** A created MR or issue is fetched, rendered to its canonical path, and the `new/`
  file is deleted. If creation fails, the `new/` file is left untouched.
- **Oplog.** One row per executed operation (command, entity, method and path, ok or error). Every
  API failure is shown in the report, and exit code 4 means some operations failed.
- **Group roots.** `push` in a group root pushes the root's `labels.yaml` and `milestones.yaml`
  (group endpoints), then each child project.

## Design

- `src/push/mod.rs`: `FilePlan`, `Op`, `Danger`, `plan_workspace(ws, client, opts) ->
  Vec<FilePlan>` and `execute(plans) -> PushReport`.
- `src/push/build.rs`: turns changes into ops (MR, issue, new, wiki, lists), with validation and
  id resolution.
- `src/push/apply.rs`: freshness checks, op execution, refresh and rewrite, oplog.
- `src/cli/push.rs`: flags, plan rendering, confirmations, exit codes.
- `src/api/endpoints/write.rs`: request builders for every write endpoint, each with a doc link.

## Tests

- Unit tests: op building for each change type (field mapping, draft title, label add and remove,
  milestone ids, state events, merge), validation errors, quick-action detection.
- Integration tests (wiremock): exact method, path and body for every op type; a refusal without a
  TTY (exit 3); `--yes` without `--allow-merge` (exit 3); `--dry-run` makes no writes; a freshness
  conflict skips the doc; a partial failure (exit 4) followed by a re-run that does not duplicate the
  comment; new MR and issue creation moves the file; wiki create, update and delete; labels CRUD.
- E2E: edit → push → pull on the container (fields, comment, reply, resolve, own-note edit, new
  issue, wiki page, label), plus a merge of an MR.

## Acceptance criteria

- [x] `scripts/check.sh` and the e2e suite pass.
- [x] Nothing is written without confirmation, `--yes` or `--dry-run` semantics.
- [x] Version 0.8.0, with a changelog entry, the AGENTS template, README and `docs/format.md`
  updated.
