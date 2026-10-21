# Changelog

All notable changes to gled are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and gled uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.0] - 2026-10-21

### Added

- Workspaces: a directory with `.gled/` (database, backups, blobs, logs) is found from any
  subdirectory, like git. Nested group/instance workspaces are recognized as ancestors.
  `.gled/` is private (mode 0700, database 0600) and git-ignored.
- `gled config list [--all] | get | set [--global] | unset [--global]`, with typed validation,
  "did you mean" suggestions and `--json`. Values resolve from `GLED_<KEY>` env vars, the
  workspace, ancestor workspaces, the global `~/.config/gled/config.toml`, then defaults. Every
  key is documented in `docs/config.md`.

### Changed

- Building from source now needs Rust 1.95 or newer.

## [0.1.0] - 2026-10-21

### Added

- `gled --version`, `--changelog` (this version's notes) and `--full-changelog`.
- `gled --agents`: writes a usage guide for coding agents into `AGENTS.md`. Re-running it updates
  only the gled-managed section.
- `gled completions <shell>` for bash, zsh, fish, elvish and PowerShell.
- Global options: `-C <dir>`, `--json`, `-v`/`-q`, `--no-input`, `--color`.
- Documented exit codes: 0 ok, 1 error, 2 usage, 3 confirmation required, 4 partial failure,
  5 blocked.

[Unreleased]: https://github.com/hxmn/gled/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/hxmn/gled/releases/tag/v0.2.0
[0.1.0]: https://github.com/hxmn/gled/releases/tag/v0.1.0
