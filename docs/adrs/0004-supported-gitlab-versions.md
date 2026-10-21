# ADR-0004: Supported GitLab versions and editions

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

Supporting old GitLab versions means extra compatibility code and a larger test matrix. The owner
chose to support only current GitLab releases.

## Decision

- Supported: **GitLab 18.0 and newer**, self-managed (CE and EE) and gitlab.com.
- gled reads `GET /version` (or `/metadata`) at `init` and caches the result for 24h on `pull`.
  - Below 18.0, commands fail with a clear message. `GLED_ALLOW_UNSUPPORTED=1` bypasses this for
    experiments only, and nothing is guaranteed in that mode.
- EE/Premium features are detected, never assumed:
  - Examples: epics, approval rules, iterations, issue weight.
  - The first call to such an endpoint records its availability in `instance_features`. A 403 or
    404 caused by licensing marks the feature unavailable.
  - Unavailable features are skipped quietly. `gled status -v` lists them.
- The e2e test container (ADR-0011) runs GitLab CE 18.x, so EE-only code paths are covered by mock
  tests only.

## Consequences

- No compatibility code for versions before 18.0.
- Corporate instances older than 18.0 are not supported.

## Alternatives considered

- Supporting ≥16.0 or ≥17.0. Rejected by the owner.
