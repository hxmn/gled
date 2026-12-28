# PLAN-0026: Adopt the engineering conventions

- Status: In progress
- Milestone: ad hoc
- Target version: none (no user-visible change, ADR-0010)
- Related ADRs: ADR-0020, ADR-0021

## Goal

The repo follows `docs/CONVENTIONS.md`, and a check keeps it that way. Users see no difference:
the CLI, file format, config keys, JSON and database stay the same.

## Key decisions

The conventions are the owner's decision, recorded in ADR-0020 with the interpretations they needed.

## Design

| Rules | Before | Change |
|-------|--------|--------|
| 1, 30 | No glossary; `ws` meant both workspace and WebSocket | `docs/TERMS.md`; one name each |
| 2, 3 | Abbreviated parameters, fields and functions | Semantic renames through rust-analyzer |
| 4 | `tests/common`, two `data` modules, two `Common` structs, `*Info` types | Domain names |
| 5 | Test names that are labels (`crud`, `paths`) | Sentences |
| 7 | About 260 plain comments, and doc comments on private items | Removed, or one line with an ADR link |
| 8, 11 | AGENTS.md asked for one commit per milestone | Atomic commits, pushed when the work is done |
| 12–28 | `setup`, `format`, `test-all`, `e2e-all`, `docs`, `docs-build` missing | Added |
| 29 | Four bash scripts | Python 3.15, `uv`, `plumbum` |
| 31–38 | `NNNN-` names, `docs/reference/`, no scenarios or backlog | ID-based names, new directories |

Fields read by `serde` or `clap` keep their external name.

## Steps

One commit each: document names, conventions and terms, scenarios and backlog, scripts, Makefile
and CI, comments, names, test names, the check.

## Tests

- The existing suite and its snapshots pass unchanged, apart from test names.
- `--help` of every command and the bash, zsh and fish completions are identical before and after.
- The e2e suite passes against the container, using the ported script.

## Acceptance criteria

- [ ] `scripts/conventions.py` passes and runs in CI.
- [ ] `make check` and `make e2e-all` pass.
- [ ] Help and completions are byte-identical to 0.20.2.

## Out of scope

- Any change to commands, flags or file formats.
