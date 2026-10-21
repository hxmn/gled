# Plan 0003: M1 — Workspace, store, config

- Status: Done
- Milestone: M1 (plan 0001)
- Target version: 0.2.0
- Related ADRs: ADR-0002, ADR-0006, ADR-0013

## Goal

gled can create, discover and open workspaces (`.gled/` with a migrated SQLite DB), and users can
inspect and change configuration with `gled config`. The keys resolve along the full precedence
chain from plan 0001 §3.4.

## Key decisions

All covered by ADR-0002, ADR-0006 and plan 0001 §3.4. Implementation details picked here:

- **Global config location.** `$GLED_CONFIG_DIR`, then `$XDG_CONFIG_HOME/gled`, then
  `~/.config/gled`, on Linux and macOS alike (CLI convention, like gh and glab). The file is
  `config.toml`, using dotted keys (`fetch.pipelines.since = "90d"`), edited with `toml_edit` so
  comments survive.
- **Path values** (`repo.path`, `tls.ca_file`). Made absolute when set; relative paths resolve
  against the cwd. Existence is not checked.
- **Scope.** Each key is either `any` (workspace or global) or `project` (only in a project
  workspace, never global). `repo.path` is `project`.
- **Value normalization.** Values are validated and canonicalized on `set` (booleans become
  `true`/`false`, sizes become `NNN{B,KiB,MiB,GiB}`, enum values lowercase), and stored as text.
- **Unknown keys.** An error that suggests the closest known key (edit distance).
- **Env override.** `GLED_<KEY>` with dots replaced by underscores and uppercased. Validated like
  `set`; an invalid env value is an error, not ignored.
- **Workspace marker.** A workspace is a directory containing `.gled/gled.db`. A `.gled/` without a
  DB is ignored, with a debug log line.

## Design

- `src/workspace/mod.rs`
  - `Kind { Project, Group, Instance }`.
  - `Workspace { root, kind }` with path helpers (`gled_dir`, `db_path`, `backups_dir`,
    `blobs_dir`, `logs_dir`, `mrs_active`, …).
  - `discover(start) -> Option<Chain>`, where `Chain { current, ancestors }` walks up the tree.
  - `create(root, kind) -> Workspace`: `.gled/` mode 0700, `.gled/.gitignore` containing `*`, the
    DB at mode 0600, and the kind recorded in `meta`.
  - `open(root)`.
- `src/store/mod.rs`
  - `Store { conn }`: `open(path)` applies the pragmas (WAL, foreign_keys, busy_timeout 5s) and
    runs the migrations (the too-far-ahead error maps to a clear message).
  - `meta_get`/`meta_set`, `config_get`/`config_set`/`config_unset`/`config_all`.
- `src/store/migrations/0001_core.sql`: `meta`, `credentials`, `config`, `sync_state`, `docs`,
  `oplog` (ADR-0006).
- `src/config/registry.rs`
  - `KeyDef { name, ty, default, scope, doc }` and `Type { Bool, Int{min,max}, Duration,
    DurationOrAll, Size, Enum(&[&str]), Path }`.
  - `validate(key, raw) -> canonical String`.
  - `markdown()`: generates `docs/config.md`.
- `src/config/mod.rs`
  - `Source { Env(var), Workspace(path), Ancestor(path), Global(path), Default }`.
  - `Resolved { key, value, source }`.
  - `Config::load(chain, global)`, `get(key)`, `list(all)`.
  - Typed accessors (`bool`, `duration`, `size`, …).
- `src/config/global.rs`: read and write the global TOML file.
- `src/cli/config.rs`: `gled config list [--all] | get KEY | set KEY VALUE [--global] | unset KEY
  [--global]`, with human output (key, value, source) and `--json`.

## Tests

- Unit tests:
  - discovery: nested subdirectories, ancestors, a `.gled` without a DB
  - create: file modes, gitignore
  - migrations: fresh DB, re-open, too-far-ahead guard
  - every validator, each with good and bad values
  - the full precedence chain: env > workspace > ancestor > global > default
  - global TOML round-trip that keeps comments
  - closest-key suggestion
- Integration tests (`tests/cli_config.rs`): set/get/unset/list in a workspace created through the
  library, `--global` with `GLED_CONFIG_DIR`, a project-scope key rejected with `--global`, an
  error outside a workspace, `--json` output.
- `docs/config.md` must match `registry::markdown()`. Run with `GLED_UPDATE_DOCS=1` to regenerate.

## Acceptance criteria

- [x] fmt, clippy and tests are green.
- [x] `gled config` works as specified, and every key in plan 0001 §3.4 is registered.
- [x] `docs/config.md` is generated and checked.
- [x] Version 0.2.0, with a changelog entry.
