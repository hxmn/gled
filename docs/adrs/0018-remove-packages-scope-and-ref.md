# ADR-0018: `gled remove packages --all` and `--ref`

- Status: Accepted (pending_destruction and missing packages amended by ADR-0019)
- Date: 2026-11-30
- Deciders: owner

## Context

`gled remove packages` lists packages with `GET /projects/:id/packages`
(<https://docs.gitlab.com/api/packages/#for-a-project>). Without a `status` filter that endpoint
returns only `default`, `deprecated` and `error` packages. It omits `hidden`, `processing` and
`pending_destruction` packages, and versionless packages unless `include_versionless=true`. Those
packages stayed in the registry after a successful run, and gled had no way to reach them. The
preview also didn't show which branch built a package, so it wasn't clear whether non-default
branches were included (they always were: selection ignores the ref).

## Decision

1. `--all` lists every package the API can return:
   - the default listing with `include_versionless=true`;
   - one extra listing each with `status=hidden`, `status=processing` and
     `status=pending_destruction` (also with `include_versionless=true`);
   - results merged and de-duplicated by package id.
   The owner chose every status over a safer subset (hidden + versionless). GitLab warns that
   `processing` packages can be broken mid-upload, and deleting a `pending_destruction` package
   repeats a deletion already under way; `--all` accepts both on purpose. Without `--all`,
   behaviour is unchanged.
2. The ref of a package is `pipeline.ref` from the list response (falling back to the deprecated
   `pipelines[0].ref`). Packages published outside CI have no ref, shown as `-`.
3. The preview gets a `by ref` breakdown (like `remove artifacts`) and a `by status` breakdown when
   any candidate is not `default`. Each candidate line shows its ref.
4. `--ref GLOB` limits candidates to packages whose ref matches. A leading `!` inverts it
   (`--ref '!master'` = every ref except master, including packages without a ref). The same
   `!` syntax applies to `remove artifacts --ref`. A ref that really starts with `!` can still be
   matched with the glob `[!]…`.
5. `--keep-latest N` is applied before `--ref`: the newest N versions of every package are kept
   whatever branch built them, so a ref filter never deletes the latest version of a package.
6. JSON output gains `ref` and `status` on each package candidate (additive).

## Consequences

- `--all` makes up to four listing requests per project instead of one.
- Hidden and versionless packages are not in the local DB (pull uses the default listing), so
  their sizes are always fetched.

## Alternatives considered

- `--all` = hidden + versionless only: safer, rejected by the owner in favour of completeness.
- `--status STATUS` (repeatable) and `--include-versionless`: more flexible, but needs knowledge
  of GitLab's status names.
- Applying `--ref` before `--keep-latest`: would keep the newest version per package *within* the
  ref selection, and could delete the overall newest version of a package. Rejected for safety.
