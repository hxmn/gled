# SCENARIO-0009: Local and remote listings agree

- Test: `list_local_matches_remote` in `tests/e2e.rs`

## Given

- A freshly pulled workspace of `gled-e2e/web`.

## When

1. `gled list RESOURCE` and `gled list RESOURCE --remote`

## Then

- Both list the same rows (ADR-0017).
