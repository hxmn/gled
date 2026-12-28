# ADR-0014: Send the token as `Authorization: Bearer`

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn (delegated to the implementer; a security fix within ADR-0005)
- Amends: ADR-0005 (the "Auth" bullet)

## Context

ADR-0005 says the PAT goes in the `PRIVATE-TOKEN` header. Some GitLab responses redirect to
another host: artifact and package downloads on gitlab.com go through a CDN. On a cross-host
redirect, reqwest strips `Authorization`, `Cookie` and `Proxy-Authorization`, but not custom
headers. A `PRIVATE-TOKEN` header would therefore be sent to the CDN.

## Decision

Send the token as `Authorization: Bearer <token>`. GitLab documents this as equivalent for
personal, project and group access tokens
(<https://docs.gitlab.com/api/rest/authentication/>). Never put the token in a custom header or in
a query parameter.

## Consequences

- No token leaks on cross-host redirects. A regression test checks this with two mock servers.
- Tests and fixtures check for the `Authorization` header instead of `PRIVATE-TOKEN`.

## Alternatives considered

- Keep `PRIVATE-TOKEN` and turn off automatic redirects. Rejected: every download would need manual
  redirect handling.
