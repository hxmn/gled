# SCENARIO-0006: MR, issue and CI actions, job logs and checkout

- Test: `actions_logs_and_checkout_work` in `tests/e2e.rs`

## Given

- A pulled workspace of `gled-e2e/web` and a CI runner.

## When

1. Approve and comment on MR 1; close and reopen issue 1
2. `gled ci run --yes`, then `gled job log ID --follow`
3. Clone the project, set `repo.path`, `gled mr checkout 1`

## Then

- The approval and the comment show in `gled mr view 1`.
- The log is followed until `Job succeeded`.
- The clone is on `feature/login`.
