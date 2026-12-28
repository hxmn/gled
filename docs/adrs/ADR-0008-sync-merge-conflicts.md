# ADR-0008: Sync, three-way merge and conflicts

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

Local files and the server can both change between syncs. The REST API has no `If-Match` or
lock-version guard. Only the merge and approve endpoints take a `sha` guard. gled must not lose
local edits and must not silently overwrite remote changes.

## Decision

### Base

Each materialized file has a **base model** in the `docs` table (ADR-0006): the normalized document
as last synced. The base is the common ancestor for every comparison.

- **local** = `parse(file)`
- **remote** = the model built from freshly fetched data

### Pull (per document)

1. If the file is missing: render from remote and write it.
2. If the file hash equals the stored hash (no local edits): render from remote and overwrite. The
   base becomes remote.
3. If the file was edited locally:
   - If it doesn't parse: leave it untouched, mark it `invalid`, and report it.
   - Otherwise back up the file to `.gled/backups/<timestamp>/…`, merge field by field (below),
     write the merged file and set the base to remote. The file now shows only the local changes
     that are still pending relative to the new base.

### Field-level merge rules

| Field kind | Rule |
|------------|------|
| Scalar (state, draft, milestone, target_branch, booleans, dates) | If local == base, take remote. If remote == base, keep local. If local == remote, nothing to do. Otherwise it's a **conflict**: keep local and record it in a `conflicts:` front-matter block |
| Set (labels, assignees, reviewers) | Apply both diffs (base→local and base→remote). If one side adds an item that the other side removes, that's a conflict recorded in `conflicts:` |
| Text (title, description, own note bodies) | `diffy` three-way merge. Overlapping hunks get git-style `<<<<<<< local` / `=======` / `>>>>>>> remote` markers in the file |
| Pending additions (new comments, replies, resolve toggles) | Always kept. A reply whose thread was deleted remotely moves to the `New comment` section, with a warning |

Conflict block, written into the front matter:

```yaml
conflicts:            # resolve the fields, then delete this block; push is blocked while it exists
  milestone: {local: v1.4, remote: v1.5}
```

### Status

`gled status` lists, per workspace:

- local changes, with a short field summary (`M` modified, `A` new file, `D` deleted wiki page)
- conflicts (`C`)
- invalid files (`!`)
- remote changes since the last pull

The remote check is cheap: `updated_after=<watermark>` with `per_page=1` for each incremental
resource. `--offline` skips it. When the network fails, status degrades gracefully to offline.

`gled diff [path]` shows the field-level diff against the base. `gled restore <path>` throws away
local edits and re-renders the file from the base.

### Push (per document)

1. A document is blocked if it is invalid or contains `conflicts:` or conflict markers.
2. **Freshness check.** gled re-GETs the entity and compares remote `updated_at` and a
   normalized-content hash with the base. If the remote changed, that document is skipped with
   "remote changed — run `gled pull`". The rest of the push continues.
3. Execute its operations (ADR-0009). Merges pass `sha=<base sha>`, so the server rejects them if
   HEAD moved.
4. Re-fetch the entity and its discussions. Update the DB and the base, then re-render the file.

A short race window remains between steps 2 and 3. That's accepted, because the REST API has no
guard against it.

### Incremental sync

- MRs, issues, pipelines and deployments are fetched with
  `updated_after = watermark − 5 min` (filters are inclusive, so rows are upserted by id).
- For every changed MR or issue, gled refetches its discussions.
- The docs don't say whether a new comment bumps the parent's `updated_at`. The e2e tests verify it
  (ADR-0011). As a fallback, each pull compares `user_notes_count` for open items.
- Watermarks advance only after a resource has synced completely, so a failed pull is safe to
  re-run.

## Consequences

- Non-overlapping edits merge on their own, as git does. Conflicts stay in the file, so no hidden
  state is needed to resolve them.
- Merge logic is the most complex module. It needs a table-driven test suite.

## Alternatives considered

- Local wins until pushed. Rejected: the user has to resolve everything by hand.
- Remote wins, with a backup. Rejected: edits get lost too easily.
