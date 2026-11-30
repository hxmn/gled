# ADR-0019: Packages that are already being deleted or gone

- Status: Accepted
- Date: 2026-11-30
- Deciders: owner (bug report against 0.18.0)
- Amends: ADR-0018 (decision 1, "`--all` lists every package")

## Context

`gled remove packages --all` (ADR-0018) also lists `pending_destruction` packages. GitLab purges
those in the background, so between the listing and the next request a package can vanish:
`GET /projects/:id/packages/:id/package_files` answered 404, and that one error aborted the whole
run (dry run included), deleting nothing. Retrying failed on a different id.
Pending packages also took part in `--keep-latest`. A newest version that was pending deletion
used up the "keep" slot, and the version that would really survive became a candidate.

## Decision

1. `--all` still lists `pending_destruction` packages, but they are never candidates and never
   count for `--keep-latest`. The preview reports them as "already pending deletion", and JSON
   carries `already_pending`.
2. Sizing never aborts the run:
   - 404 on `package_files`: the package is already gone. It is dropped from the candidates and
     reported (id, name, version, status) as `gone`.
   - Any other error: the package stays a candidate with an unknown size (counted as 0) and is
     reported in `size_unknown`. The command then exits 4 (partial), after the dry run or the
     deletions.
3. A 404 on `DELETE` means the item is already gone: it is reported as `gone`, not as a failure.
   This applies to artifacts and packages.
4. Other deletion errors keep the existing behaviour: the batch continues, they are listed as
   `FAILED`, and the exit code is 4.

## Consequences

- A run against a registry that GitLab is purging finishes, and reports what it couldn't see.
- JSON gains `already_pending`, `gone` and `size_unknown` on `packages`, and `gone` on results
  (additive).

## Alternatives considered

- Fetching sizes for pending packages and deleting them again: GitLab already deletes them, and
  their files can be gone at any moment.
- Treating every sizing error as fatal: one transient error would block the whole cleanup.
