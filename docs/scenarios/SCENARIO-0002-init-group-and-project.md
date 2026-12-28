# SCENARIO-0002: Initialize a group and a project

- Test: `groups_and_projects_are_initialized` in `tests/e2e.rs`

## Given

- The seeded group `gled-e2e`, with one archived project.

## When

1. `gled init --no-pull grp --group gled-e2e`
2. `gled init --no-pull single --project gled-e2e/web`
3. `gled doctor` in a child of the group workspace

## Then

- The group workspace has `backend/api` and `web`. The archived `old` is skipped.
- Each child has its own database.
- `doctor` finds no problem.
