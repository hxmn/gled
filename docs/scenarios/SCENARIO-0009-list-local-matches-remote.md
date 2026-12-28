# SCENARIO-0009: Local and remote listings agree

- Test: `local_and_remote_listings_match` in `tests/e2e.rs`

## Given

- A freshly pulled workspace of `gled-e2e/web`.

## When

1. `gled list RESOURCE` and `gled list RESOURCE --remote`

## Then

- Both list the same rows (ADR-0017).
