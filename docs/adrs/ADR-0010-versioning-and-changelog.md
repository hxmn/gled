# ADR-0010: Versioning and changelog

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

gled must follow semver, bump its version automatically with each change, and print changelogs
(`--changelog` for the current version, `--full-changelog` for all of them) from the binary itself.

## Decision

- **Source of truth.**
  - The version lives in `Cargo.toml` and is read at compile time through `CARGO_PKG_VERSION`.
  - The changelog is `CHANGELOG.md` in [Keep a Changelog 1.1](https://keepachangelog.com/en/1.1.0/)
    format, embedded with `include_str!`.
- **Bump rules.** Every task that changes behaviour visible to users bumps the version and adds a
  changelog section as part of the same change. The agent does this (`AGENTS.md` → Workflow).
  - Before 1.0.0:
    - New feature or breaking change: bump MINOR (0.X.0).
    - Fix or internal improvement visible to users: bump PATCH.
  - From 1.0.0: standard semver.
  - Workspace DB schema changes are forward-only migrations. A breaking change to the file format
    (`meta.format`) counts as breaking.
  - Changes to docs, tests or CI alone don't bump.
  - 1.0.0 is declared only by the owner.
- **Changelog sections.**
  - Each section is `## [X.Y.Z] - YYYY-MM-DD` with `Added`, `Changed`, `Fixed`, `Removed`,
    `Security` subsections.
  - `## [Unreleased]` may collect work in progress, but it must be empty at commit time.
- **Guard test.** A unit test fails when `CHANGELOG.md` has no section for the current version, or
  when `## [Unreleased]` has content. A forgotten bump fails `cargo test` and CI.
- **Output.**
  - `gled --changelog` prints the section for the current version.
  - `gled --full-changelog` prints the whole file.
  - Both strip link reference definitions so the terminal output stays clean.
- **Release.** When a version bump lands on `main` (on GitHub), CI tags `vX.Y.Z`, builds the
  binaries and creates a GitHub release whose notes are `gled --changelog` (ADR-0012).

## Consequences

- No extra release tooling to learn, and bumps happen per task as requested.
- The guard test enforces the discipline.

## Alternatives considered

- Conventional commits with git-cliff and cargo-release. Rejected: changelog quality would depend on
  commit discipline.
- A release-plz bot. Rejected: bumps would happen at release time, not per task.
