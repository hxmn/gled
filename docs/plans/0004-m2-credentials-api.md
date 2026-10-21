# Plan 0004: M2 — Credentials and API foundation

- Status: Done
- Milestone: M2 (plan 0001)
- Target version: 0.3.0
- Related ADRs: ADR-0003, ADR-0004, ADR-0005, ADR-0011, ADR-0013

## Goal

gled can store and resolve a GitLab token (db, keyring or hosts-file backend, env overrides,
inheritance from ancestor workspaces). It talks to GitLab through a robust client (TLS options,
pagination, retries, concurrency limit, typed errors). `gled auth status|login|logout` manages and
verifies credentials. A Docker-based GitLab CE 18.11 harness exists for e2e tests.

## Key decisions

Covered by ADR-0003, ADR-0004 and ADR-0005. Implementation details picked here:

- **Workspace identity.**
  - Every workspace records `meta.base_url` (for example `https://gitlab.example.com` or
    `https://host/gitlab`) and `meta.host` (`host[:port]`). Init (M3) fills them in.
  - The credentials table is keyed by host.
  - In M2, `gled auth login --url` sets them on an existing workspace.
- **Credential resolution with no workspace** (used by `init` and `auth --url`): `GLED_TOKEN`, then
  `GITLAB_TOKEN`, then the hosts-file entry for the host.
- **Retries.** A hand-written retry loop (about 40 lines) instead of `backon`. The delays come from
  `Retry-After` or `RateLimit-Reset`, which a generic backoff crate can't express cleanly.
  Exponential backoff with jitter: 1s, 2s, 4s, 8s, capped at 30s; at most 5 attempts.
  - GET and HEAD: retry on 429, 502, 503, 504, timeouts and connection errors.
  - Other methods: retry only on 429 and on connection errors before the request was sent.
- **Async.** The CLI stays synchronous. Commands that need the network create a multi-thread
  tokio runtime on demand (`Ctx::block_on`).
- **Token handling.** The token is held in `Secret` (its Debug and Display print `***`). It is sent
  only as `Authorization: Bearer` (ADR-0014, which keeps it from leaking on cross-host redirects)
  and never logged. Request logs show method and URL only.
- **Version gate.** Parse `major.minor` from `/metadata` `version`. Below 18.0, fail unless
  `GLED_ALLOW_UNSUPPORTED=1`.
- **Token metadata.**
  - `GET /personal_access_tokens/self` provides scopes and expiry. If it fails with 401, 403 or 404
    (OAuth or other token types), the scopes are recorded as unknown.
  - Write access counts as available if the scopes include `api` or the `granular_scopes` are
    non-empty, or the scopes are unknown.
  - Expiry within 14 days gives a warning.
- **glab import.** Read `$GLAB_CONFIG_DIR/config.yml`, else `$XDG_CONFIG_HOME/glab-cli/config.yml`,
  else `~/.config/glab-cli/config.yml`, then `hosts.<host>.token`. The file is never written.
- **E2E container.**
  - `gitlab/gitlab-ce:18.11.13-ce.0` (it has arm64 images), named `gled-e2e-gitlab`, on
    `localhost:${GLED_E2E_PORT:-8929}`, with omnibus settings trimmed for low memory.
  - A root PAT is created with `gitlab-rails runner` and written to
    `target/e2e/gitlab.env` (`GLED_E2E_URL`, `GLED_E2E_TOKEN`), which is git-ignored.

## Design

- `src/auth/mod.rs`
  - `Secret`.
  - `Backend { Db, Keyring, HostsFile, Inherit }`.
  - `CredSource { Env(var), Workspace(path), Keyring(host), HostsFile(path) }`.
  - `Credential { token, source }`.
  - `resolve(chain, host) -> Option<Credential>`, `store(ws, host, base_url, backend, token)`,
    `forget(ws, host)`, `record_verification(ws, host, info)`.
- `src/auth/hosts.rs`: the `hosts.toml` read/write (mode 0600), using `toml_edit`.
- `src/auth/keyring.rs`: `available()`, `get`, `set` and `delete` (service `gled`, account `<host>`).
- `src/auth/glab.rs`: `import_token(host)`.
- `src/api/mod.rs`
  - `ClientOptions { base_url, token, concurrency, timeout, ca_file, insecure }` and
    `Client::new(opts)`.
  - `request(method, path) -> RequestBuilder` (query, json body).
  - `send() -> ApiResponse { status, headers, body: Value }`, `get<T>()`.
- `src/api/error.rs`: `ApiError`, with message extraction from GitLab error bodies and TLS and
  connect hints.
- `src/api/pagination.rs`: `Pager` (offset via `x-next-page`, falling back to `Link rel=next`;
  keyset via `Link rel=next`) and `next_page()`, `collect_all()`.
- `src/api/retry.rs`: `RetryPolicy` and `delay_for(attempt, headers)`.
- `src/api/endpoints/meta.rs`: `metadata()`, `current_user()`, `token_self()`, each with a
  docs.gitlab.com link. Typed models are in `src/api/models.rs`.
- `src/api/version.rs`: `GitlabVersion` parsing and `check_supported()`.
- `src/cli/auth.rs`
  - `gled auth status [--url URL]`: shows source, user, scopes, expiry and GitLab version, and
    records the verification in the DB.
  - `gled auth login [--url URL] [--token-stdin] [--store db|keyring|hosts-file]`.
  - `gled auth logout [--url URL]`.
- `scripts/e2e-gitlab.sh up|token|seed|down|status`, and `tests/e2e.rs` (ignored unless
  `GLED_E2E=1`). In M2, seeding is only a smoke check: connect and run `auth status`.

## Tests

- Unit tests:
  - `Secret` redaction
  - hosts.toml round-trip and its 0600 mode
  - glab config parsing
  - credential precedence: env > workspace (db) > inherit to ancestor > hosts-file
  - version parsing and the gate
  - retry delay computation: Retry-After in seconds or as a date, RateLimit-Reset, exponential
  - Link header parsing
  - error-body message extraction
- Wiremock tests (`tests/api_client.rs`, through the library):
  - offset pagination across 3 pages, and keyset traversal via `Link`
  - 429 with `Retry-After: 1` followed by 200
  - 503 retried for GET but not for POST
  - 401 and 403 mapping
  - the `PRIVATE-TOKEN` header is sent, and the User-Agent is `gled/x.y.z`
  - the concurrency limit is respected (concurrent in-flight count ≤ N)
- CLI tests (`tests/cli_auth.rs`): `auth login --token-stdin --store db` against wiremock, then
  `auth status --json`, `logout`, and env override.
- E2E: `auth status` against the container.

## Acceptance criteria

- [x] fmt, clippy, tests and deny are green.
- [x] `gled auth status` works against wiremock and against the container.
- [x] The credential precedence matrix is covered.
- [x] Version 0.3.0, with a changelog entry and an updated AGENTS template.
