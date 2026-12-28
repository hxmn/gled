# ADR-0015: How discussions are kept in sync

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn (delegated to the implementer; refines ADR-0008 "Incremental sync")

## Context

ADR-0008 assumed that a new comment bumps the parent MR's or issue's `updated_at`, with
`user_notes_count` as a fallback. The e2e check on GitLab CE 18.11.13 shows otherwise. **Adding,
editing or deleting a note and resolving a thread do not change the parent's `updated_at`.** Only
the note's own `updated_at` changes. `user_notes_count` changes only when notes are added or
deleted.

## Decision

Each `pull` refetches the discussions of an MR or issue if **any** of these is true:

1. The parent itself changed: it appears in the `updated_after=<watermark − 5 min>` listing.
2. The project events say someone commented on it.
   - The request: `GET /projects/:id/events?action=commented&after=<watermark date − 1 day>`.
   - The events carry `note.noteable_type` and `noteable_iid`.
   - This catches new comments on closed items cheaply.
3. It is **open** (opened MRs and issues). Edits and resolves leave no other trace, and open items
   are where they happen. Open items are listed with `state=opened` every pull.
4. `--full` or a periodic reconcile (`sync.reconcile_every`) is running: then everything is
   refetched.

`push` does not rely on this: it re-fetches an entity and its discussions right before writing
(ADR-0008, freshness check).

## Consequences

- Each pull costs about one extra request per open MR or issue. For typical projects with tens of
  open items that is acceptable. `--only` can narrow a pull.
- Edits to comments on *closed* items show up only after the next `--full` or reconcile. That is
  documented.

## Alternatives considered

- Relying on `updated_at`. Rejected: verified wrong.
- Refetching every item's discussions on every pull. Rejected: too expensive for large histories.
