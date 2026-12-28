# ADR-0012: Platforms, distribution and license

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Decision

- **Platforms.**
  - Supported: Linux and macOS on `x86_64` and `aarch64`. Linux builds target glibc
    (`*-unknown-linux-gnu`).
  - Windows is not supported in v1. Code should avoid needless Unix-only assumptions, but
    Unix-specific behaviour such as file modes is fine behind `cfg(unix)`.
- **Toolchain.** Rust stable, edition 2024. `rust-version` in `Cargo.toml` is the oldest stable that
  CI verifies, and it is raised only deliberately.
- **CI** (GitHub Actions, `.github/workflows/ci.yml`): fmt, clippy, test (ubuntu-latest and
  macos-latest), `cargo deny check`.
- **Release** (`.github/workflows/release.yml`):
  - Triggers on push to `main`. If `v$VERSION` isn't tagged yet, CI creates the tag.
  - Builds a target matrix: `x86_64-unknown-linux-gnu` and `aarch64-unknown-linux-gnu` on native
    runners, plus `aarch64-apple-darwin` and `x86_64-apple-darwin`.
  - Uploads `gled-vX.Y.Z-<target>.tar.gz` and `.sha256` to a GitHub release whose notes come from
    `gled --changelog`.
  - `cargo install --git https://github.com/hxmn/gled` also works.
- **License.** `MIT OR Apache-2.0`, with `LICENSE-MIT` and `LICENSE-APACHE` at the root.

## Consequences

- Testers in other environments can download a prebuilt binary for any pushed version.
- The aws-lc-rs TLS provider needs cmake and a C compiler at build time. Native runners have both.

## Alternatives considered

- `dist` (cargo-dist). Deferred: a hand-written matrix is simple and transparent. `dist` can be
  adopted later for installers or Homebrew.
- Supporting Windows. Deferred.
