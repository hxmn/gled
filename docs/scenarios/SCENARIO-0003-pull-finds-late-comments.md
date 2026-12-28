# SCENARIO-0003: An incremental pull finds comments on merged MRs

- Test: `init_with_pull_and_incremental_comment_detection` in `tests/e2e.rs`

## Given

- The seeded group `gled-e2e`.

## When

1. `gled init grp --group gled-e2e`, which also pulls
2. `gled status --exit-code` in `grp/web`
3. Comment on the merged MR through the API
4. `gled pull`

## Then

- MRs, issues, wiki pages and jobs are stored; CI variable values are not.
- The files exist and parse back, and the status is clean.
- The new comment is in the database, although GitLab did not bump `updated_at` (ADR-0015).
