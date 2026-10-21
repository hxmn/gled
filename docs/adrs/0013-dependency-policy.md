# ADR-0013: Dependency selection and policy

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

The crate landscape was surveyed on 2026-10-21. Some popular crates are deprecated: `serde_yaml` is
archived, `serde_yml` is unsound, `backoff` is unmaintained. Several crates had releases in the last
few days.

## Decision

### Freshness policy

- Do not adopt a crate release that is less than **14 days old**. Use the previous release.
- Exception: security fixes. For example, `rustls ≥ 0.23.46` fixes the 2026 RUSTSEC advisories and
  is required.
- `cargo deny` enforces advisories and the license allow-list (MIT, Apache-2.0, BSD-2/3, ISC,
  Unicode-3.0, Zlib, MPL-2.0).

### Selected crates

The versions are those current on 2026-10-21. Re-check the freshness policy when adding a crate.

| Need | Crate |
|------|-------|
| CLI | `clap` 4.6 (derive), `clap_complete` (`gled completions <shell>`) |
| HTTP | `reqwest` 0.13 (default features: rustls, platform verifier, system proxy) |
| Async | `tokio` 1.53 (LTS line) |
| SQLite | `rusqlite` 0.40 (`bundled`), `rusqlite_migration` 2.6 |
| Serialization | `serde`, `serde_json`, `serde-saphyr` 1.3 (YAML; 2.0 too fresh) |
| Text merge | `diffy` 0.5 (`IncompleteHunkStyle::Git`, Git conflict markers) |
| Markdown scanning | `pulldown-cmark` 0.13 (offset iterator, for sectioning where needed) |
| Prompts | `inquire` 0.9 (fuzzy select, password) |
| Keyring | `keyring` 4.x with the platform stores (`keyring-core` once it is 14+ days old) |
| Durations | `humantime` 2.4 |
| Date/time | `jiff` (spans, time zones, serde) |
| Errors | `thiserror` 2 (library modules), `anyhow` (CLI boundary) |
| Logging and progress | `tracing`, `tracing-subscriber` (env-filter), `indicatif` 0.18, `tracing-indicatif` |
| Retry and rate limits | `backon` 1.6, `tokio::sync::Semaphore` |
| Tables and colour | `comfy-table`, `anstream`/`anstyle` (honour `NO_COLOR`) |
| Hashing | `blake3` (file and content hashes) |
| Globs | `globset` |
| Tests | `wiremock` 0.6, `assert_cmd`, `predicates`, `insta`, `tempfile`, `assert_fs`, `proptest` |

### Other choices

- **Git integration** (`repo.path`): shell out to the user's `git` binary, so their config,
  credentials and hooks apply. No `git2` or `gix`.
- **GitLab API**: own client (ADR-0005), not the `gitlab` crate.

## Consequences

- A predictable, maintained dependency set. Adding a crate means checking this policy, and
  significant additions get an ADR.

## Alternatives considered

- `serde_yaml_ng` and `serde_norway`. Rejected: stale, and they depend on unmaintained libyaml
  bindings.
- `dialoguer`. Rejected: fuzzy select needs an extra feature, and `inquire` has better coverage.
- `similar` for merging. Rejected: its merge support is too new.
