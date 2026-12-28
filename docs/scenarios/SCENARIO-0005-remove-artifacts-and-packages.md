# SCENARIO-0005: Remove artifacts and packages

- Test: `old_artifacts_and_packages_are_removed` in `tests/e2e.rs`

## Given

- A finished pipeline with artifacts, and two versions of a generic package.

## When

1. `gled remove artifacts --older-than 1s --no-keep-latest-per-ref`, without and with `--yes`
2. `gled remove packages --all --ref '!no-such-branch' --dry-run`
3. `gled remove packages --keep-latest 1 --yes`, then `--keep-latest 0 --yes`

## Then

- Without `--yes` and without a terminal it exits with 3.
- The artifacts are gone.
- The newest version is never a candidate, and only it is left after `--keep-latest 1`.
