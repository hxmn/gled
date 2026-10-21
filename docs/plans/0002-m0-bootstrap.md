# Plan 0002: M0 — Bootstrap and meta flags

- Status: Done
- Milestone: M0 (plan 0001)
- Target version: 0.1.0
- Related ADRs: ADR-0010, ADR-0011, ADR-0012, ADR-0013

## Goal

A buildable `gled` binary with the meta flags (`--version`, `--changelog`, `--full-changelog`,
`--agents`, `--help`), `gled completions <shell>`, global options, exit-code mapping, logging, and
CI/release workflows, so every later milestone ships a downloadable binary.

## Key decisions

- **Exit codes, changelog format and the AGENTS.md marker behaviour.** Covered by plan 0001 §2/§3.3
  and ADR-0010.
- **Meta-flag exclusivity** (implementation detail). The four meta flags form a clap `ArgGroup`, so
  at most one is allowed. Combining one with a subcommand is rejected in dispatch with a usage error
  (exit 2). Global options such as `-C` still work with `--agents`.
- **`--agents` target** (implementation detail). It writes to `<-C dir or cwd>/AGENTS.md`.
- **MSRV** (implementation detail). `rust-version` is set to the oldest toolchain the dependency set
  builds with, and the CI `msrv` job checks it.

## Design

- `src/main.rs`: calls `gled::cli::main()` and returns its `ExitCode`.
- `src/lib.rs`: modules `cli`, `meta`, `output`, `exit`, `logging`.
- `src/exit.rs`: an `Exit` enum (Ok=0, Error=1, Usage=2, ConfirmationRequired=3, Partial=4,
  Blocked=5) and an `ExitError` type that carries a code (`thiserror`). `main` downcasts anyhow
  errors to find the code and defaults to 1.
- `src/cli/mod.rs`: the `Cli` parser, `GlobalArgs` (`-C`, `--json`, `-v`/`-q`, `--no-input`,
  `--color`), the `Command` enum (M0 has `Completions` only), and dispatch.
- `src/meta/changelog.rs`: the embedded `CHANGELOG.md`, `sections()`, `section_for(version)`,
  `strip_link_refs()`, and the guard tests.
- `src/meta/agents.rs`: the embedded `templates/AGENTS.md.tmpl`, rendered with the version. It
  writes the content between the markers, or appends it, and reports Created/Updated/Unchanged.
- `src/logging.rs`: tracing-subscriber writing to stderr. The level comes from `-v`/`-q`;
  `GLED_LOG` overrides it.
- `src/output.rs`: the color choice (honours `NO_COLOR` and `--color`), and the json flag carried
  in a context.
- Repo files: `Cargo.toml`, `CHANGELOG.md`, `README.md`, `LICENSE-MIT`, `LICENSE-APACHE`,
  `.gitignore`, `rustfmt.toml`, `deny.toml`, `.github/workflows/{ci,release}.yml`,
  `scripts/crate-age.sh`.

## Tests

- Unit tests: changelog parsing (sections, current version, Unreleased empty, link-ref stripping),
  and the agents marker logic (create, append, update, unchanged, preserving surrounding text).
- Integration tests (`tests/cli_meta.rs`, using assert_cmd):
  - `--version`, `--changelog`, `--full-changelog`
  - `--agents` run twice, checking the file content
  - a meta flag combined with a subcommand gives exit 2
  - `completions bash`
  - no arguments prints help

## Acceptance criteria

- [x] fmt, clippy (`-D warnings`) and tests are green.
- [x] `gled --version` prints `gled 0.1.0`, and the changelog flags print the right content.
- [x] `gled --agents` is idempotent and preserves user content.
- [x] `cargo deny check` passes.
- [x] The workflow YAML is syntactically valid.
