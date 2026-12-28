# SCENARIO-0007: `follow` shows a pipeline from start to finish

- Test: `follow_sees_a_pipeline_finish` in `tests/e2e.rs`

## Given

- A workspace of `gled-e2e/web` and a CI runner.

## When

1. `gled follow --json --interval 2s` in the background
2. `gled ci run --yes`

## Then

- Within 200 s: a pending or running state, a successful job, and the successful pipeline.
