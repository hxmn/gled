# ADR-0020: Adopt the Rust engineering conventions

- Status: Accepted
- Date: 2026-12-28
- Deciders: hxmn

## Context

The owner supplied a set of Rust engineering conventions and asked for the repo to be reviewed
against them and for them to be enforced. Some of them contradict earlier choices: bash scripts,
one commit per milestone, bare `NNNN-` document names, and free use of comments.

## Decision

- `docs/CONVENTIONS.md` is binding. Where an older document disagrees, the conventions win.
- They supersede these parts of earlier decisions:
  - ADR-0001: ADRs and plans are named `ADR-NNNN-<slug>.md` and `PLAN-NNNN-<slug>.md`.
  - ADR-0011: the container script is `scripts/e2e-gitlab.py`, and the scenarios are described in
    `docs/scenarios/`.
- `scripts/conventions.py` checks the rules a script can check. It runs in `make lint`,
  `make check` and CI.
- Two rules needed an interpretation:
  - A "link to the ADR" in a code comment is its ID (`ADR-0021`), the form rule 9 uses.
  - Text that `clap` prints as help is output, not a comment, so doc comments on private `clap`
    fields stay.
- These are left as they are:
  - Released migrations keep their comments, because released migrations are never edited.
  - Released changelog sections keep the names that were current when they were written.

## Consequences

- Development needs `uv` and Python 3.15. Users of released binaries need neither.
- `make install` needs `uv` for the completions. `NO_COMPLETIONS=1` skips them.

## Alternatives considered

- Relying on review alone. Rejected: most of this repo is written by agents across many sessions,
  and a failing check carries over between sessions better than a document does.
