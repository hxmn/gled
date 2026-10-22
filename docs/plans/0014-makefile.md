# Plan 0014: Makefile for common development tasks

- Status: Done
- Milestone: ad hoc
- Target version: none (development tooling only; no user-visible change, ADR-0010)
- Related ADRs: ADR-0010, ADR-0011

## Goal

`make` targets for everyday project control: `install`, `build`, `run`, `test` and `lint`. A few
helpers sit alongside them, all thin wrappers over the cargo commands and scripts that AGENTS.md
already prescribes.

## Key decisions

None. The Makefile only wraps existing commands.

## Design

| Target | Command |
|--------|---------|
| `help` (default) | List the targets |
| `build` | `cargo build --release --locked` |
| `install` | `cargo install --path . --locked` (into `~/.cargo/bin`; `PREFIX=…` passes `--root`) |
| `run` | `cargo run -- $(ARGS)`, e.g. `make run ARGS="status --offline"` |
| `test` | `cargo test --all-features` |
| `lint` | `cargo fmt --check` and `cargo clippy -D warnings` |
| `fmt` | `cargo fmt --all` |
| `check` | `scripts/check.sh` (the pre-commit gate) |
| `e2e` | `scripts/e2e-gitlab.sh up`, then the ignored e2e tests |
| `e2e-stop` | Stop the e2e containers |
| `clean` | `cargo clean` |

## Acceptance criteria

- [x] Every target works. `make help` lists them.
- [x] README and AGENTS.md mention the Makefile.
