# Plan 0008: M6 — Status, diff, restore, merge on pull

- Status: Done
- Milestone: M6 (plan 0001)
- Target version: 0.7.0
- Related ADRs: ADR-0007, ADR-0008, ADR-0015

## Goal

Local edits and remote changes coexist safely:

- `gled pull` three-way merges files that were edited locally.
- `gled status` lists local changes, conflicts, invalid files and remote changes waiting to be
  pulled.
- `gled diff` shows field-level changes.
- `gled restore` discards local edits.

## Key decisions

Covered by ADR-0008. Implementation details picked here:

- **Title is merged as a scalar.** A conflict goes into the `conflicts:` block rather than markers,
  because conflict markers inside YAML would make the file unparseable. Description and note bodies
  are merged as text with diffy. diffy's `ours`/`theirs` markers are relabelled
  `<<<<<<< local` / `>>>>>>> remote`.
- **Index hash after a merge.** After writing a merged file, `docs.hash` is set to the hash of the
  *pure remote render*, not of the merged text. The file therefore still counts as locally modified,
  so the next pull merges again instead of overwriting pending edits. `docs.base` becomes the remote
  model.
- **Threads.** Remote threads are the truth. Per thread:
  - A local pending reply is carried over.
  - A local resolve toggle (local ≠ base) wins.
  - Locally edited note bodies are merged three-way.
  - A thread deleted remotely while it has a pending reply moves the reply to the new comments,
    with a warning.
  - New local comments are always kept.
- **Set fields** (labels, assignees, reviewers): base→local and base→remote diffs are applied
  together. An item added on one side and removed on the other is a conflict.
- **Wiki pages.** Text merge with markers.
- **labels.yaml and milestones.yaml.** When both sides changed, the file is left alone and reported
  as `needs manual merge`. The base is not advanced, so the report repeats until the user resolves
  it with `gled restore` or by matching the remote.
- **Unparseable local files.** Left alone and reported as invalid.
- **Backups.** Before any merge rewrite, the previous file is copied to
  `.gled/backups/<UTC timestamp>/<path>`.
- **`gled status [--offline] [--exit-code]`.**
  - Local entries:
    - `M` modified, with a change summary
    - `A` new (`mrs/new/*`, `issues/new/*`, untracked `wiki/*` files)
    - `D` deleted: tracked wiki pages or label entries removed locally. Deleted MR/issue files are
      re-created by pull and shown as `missing`.
    - `C` conflict: a `conflicts:` block or conflict markers
    - `!` invalid
  - Remote: for each incremental resource, `updated_after=<watermark>&per_page=1` reads the count
    from `x-total` (`100+` when it is capped). Comment events are counted the same way. On a network
    error the remote line just reads "unavailable".
  - Group and instance roots aggregate their children, one section per project.
  - With `--exit-code`: 0 clean, 1 local changes, 5 conflicts or invalid files.
- **Own notes.** A note counts as yours when its base author equals the workspace's verified
  username, read from the nearest `credentials.username` in the chain. Edits to other people's notes
  show as `ignored edit of @user's note`.
- **`gled diff [PATH…]`.** Human output prints the field changes, then unified diffs of the text
  fields (description, edited notes, wiki content). `--json` prints the change list.
- **`gled restore PATH…`.**
  - A tracked file is rewritten from its base (re-created if missing), and its index hash is reset.
  - Untracked new files are refused ("delete the file instead").

## Design

- `src/changes.rs`: the `Change` enum and `doc_changes(base, local, me)`, plus `list_changes` and
  `wiki_changes`. The push planner in M7 reuses this.
- `src/merge.rs`: `merge_docs(base, local, remote) -> Merged { doc, conflicts, warnings }`,
  `merge_text(base, local, remote) -> (String, bool)`, and the set and scalar helpers.
- `src/files/mod.rs`: the modified-file path now merges, writes backups, and uses the hash rule
  above. `FilesReport` gains `merged`, `conflicted` and `invalid`.
- `src/status.rs`: `local_status(ws, store, me) -> Vec<Entry>` and
  `remote_status(client, store, pid)`.
- `src/cli/{status,diff,restore}.rs`.

## Tests

- Table-driven merge tests for every field kind (scalar, set, text) across all base/local/remote
  combinations (unchanged, only local, only remote, both same, both different). Thread
  carry-over, a deleted thread with a pending reply, and conflict marker labels are covered too.
- `doc_changes` unit tests: every change type, and own vs foreign notes.
- Integration tests (wiremock fixtures):
  - Edit labels and description locally, change the title and milestone remotely, pull: the file
    contains both, with no conflicts.
  - Same field changed on both sides: a `conflicts:` block, and `status` shows `C` with exit 5
    under `--exit-code`.
  - The description changed on both sides at the same lines: markers in the file.
  - `status --offline` output snapshot. `status` reports remote counts via `x-total`.
  - `diff` JSON. `restore` brings back the base and the file is clean.
  - An invalid file is reported, and pull does not touch it.

## Acceptance criteria

- [x] `scripts/check.sh` passes, and the e2e suite passes.
- [x] Merges never lose a local edit; this is checked by tests.
- [x] Version 0.7.0, with a changelog entry and an updated AGENTS template and README.
