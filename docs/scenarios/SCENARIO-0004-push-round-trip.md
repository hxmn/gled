# SCENARIO-0004: Push edits and undo them

- Test: `pushed_edits_reach_the_server_and_can_be_undone` in `tests/e2e.rs`

## Given

- A pulled workspace of `gled-e2e/web`.

## When

1. Add a label and a comment to MR 1, a new issue and a new wiki page
2. `gled push --yes`
3. Undo: remove the label, close the issue, delete the page
4. `gled push --yes`, then again with `--allow-delete`

## Then

- The server has all four changes and the status is clean.
- Deleting without `--allow-delete` exits with 3.
- After the second push the page is gone and the issue is closed.
