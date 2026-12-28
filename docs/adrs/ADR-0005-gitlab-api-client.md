# ADR-0005: Custom thin GitLab REST v4 client

- Status: Accepted (the auth header was amended by ADR-0014)
- Date: 2026-10-21
- Deciders: hxmn

## Context

gled needs about 25 GitLab endpoint families. It needs incremental sync with `updated_after`, both
offset and keyset pagination, careful rate-limit handling, the raw JSON (stored for analysis), and
TLS that works with corporate CAs. Two candidates were weighed:

- The `gitlab` crate (Kitware) covers the endpoints, but it makes a semver-breaking release every
  month, pulls in heavy dependencies, and its bundled client can't take a custom CA.
- GraphQL is efficient for bulk reads, but it would mean a second API surface with complexity limits.

## Decision

- **Client.** gled has its own client module (`src/api/`) on `reqwest` (async, rustls) and `serde`,
  using **REST v4 only**. GraphQL may be added later for specific gaps (for example, work-item-only
  fields), but only through a new ADR.
- **Official docs.** Every endpoint function is written against the official docs and carries a doc
  comment linking the docs.gitlab.com page it implements.
- **Auth.** The `PRIVATE-TOKEN` header carries the PAT. The User-Agent is `gled/<version>`.
- **Responses are kept raw.** Each response is kept as `serde_json::Value` for storage and
  deserialized into lenient typed models (`#[serde(default)]`, unknown fields ignored) for logic.
- **Pagination.** Keyset pagination where an endpoint supports it, offset elsewhere. gled follows
  the `Link` / `x-next-page` headers and never relies on `x-total`, which GitLab omits above 10k
  results. `per_page=100`.
- **Rate limits and retries.**
  - A per-host `tokio::sync::Semaphore` caps requests in flight (`api.concurrency`, default 8). It is
    shared across projects during recursive operations.
  - gled honours `Retry-After` and the `RateLimit-*` headers.
  - It retries 429, 502, 503 and 504 and connection errors with exponential backoff and jitter
    (`backon`), up to 5 attempts.
  - It never retries non-idempotent requests unless the failure happened before the request was
    sent.
- **Timeouts.** `api.timeout` (default 30s) per request, and a longer one for blob downloads.
- **TLS.**
  - Certificates are verified against the system trust store (rustls platform verifier).
  - `tls.ca_file` adds a PEM bundle on top of the system roots.
  - `tls.insecure=true` turns verification off, with a loud warning on every run.
  - The standard `HTTP(S)_PROXY` / `NO_PROXY` environment variables are honoured.
- **Errors.** HTTP errors map to typed errors with actionable hints:
  - 401: token invalid or expired.
  - 403: missing scope or role.
  - 404: not found, or no access.
  - 409 and 422: GitLab's validation message is surfaced.

## Consequences

- More code to own, but every request is transparent and easy to mock (wiremock), and there is no
  dependency churn.
- API-shape changes in future GitLab versions have to be tracked by hand. Raw JSON storage softens
  this.

## Alternatives considered

- The `gitlab` crate. Rejected for the reasons above.
- GraphQL for bulk reads with REST for writes. Rejected as too complex for v1.
