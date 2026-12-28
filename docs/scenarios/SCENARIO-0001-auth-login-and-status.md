# SCENARIO-0001: Log in and show the status

- Test: `login_stores_a_working_token` in `tests/e2e.rs`

## Given

- An empty project workspace.

## When

1. `gled auth login --url URL --token-stdin`
2. `gled --json auth status`

## Then

- The user is `root` and the server version starts with `18.`.
- The token has the `api` scope and `can_write` is true.
