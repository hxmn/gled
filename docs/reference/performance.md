# Performance baseline

Measured 2026-10-22 with a release build of gled 0.12.0 against the e2e GitLab CE 18.11.13
container (4 vCPU / 11 GB aarch64 host, GitLab on the same machine), `api.concurrency=8`.

| Scenario | Data | Requests | Wall time |
|----------|------|----------|-----------|
| `gled init --project gled-e2e/web` (first full pull) | 5 MRs, 7 issues, 40 notes, 13 pipelines, 26 jobs, wiki, 2 packages | 77 | 3.3 s |
| `gled pull` right after (incremental, nothing changed) | same | 44 | 1.5 s |

The resulting database is 620 KB.

## Where requests go

- **Every pull.**
  - Full-refresh groups: project, members, labels, milestones, five repo endpoints, wiki,
    environments, schedules, variables, and packages plus one request per package for its files.
  - One `events?action=commented` request (ADR-0015).
  - One listing each for MRs, issues, pipelines (plus child pipelines) and deployments.
- **Per open MR or issue.** One discussions request, plus one approvals request per MR (ADR-0015:
  open items are always refreshed, because comments do not bump `updated_at`).
- **Per changed MR or issue.** Discussions, plus approvals for MRs.
- **Per changed pipeline.** Detail, jobs and trigger jobs: 3 requests.
- **First pull.** The above for *every* MR and issue in the project's history, and for every
  pipeline inside `fetch.pipelines.since` (default 90 days).

## Scaling expectations and knobs

- **Rough cost of a first pull.** About `20 + 2 × MRs + issues + 3 × pipelines(90d)` requests. On
  gitlab.com, the authenticated limit is 2,000 requests per minute per user. A project with 5,000
  MRs, 3,000 issues and 2,000 recent pipelines needs about 19,000 requests, roughly 10 minutes at
  the limit.
- **Rate limiting.** gled slows down on its own when `RateLimit-Remaining` drops below 10% of the
  limit, and waits for `RateLimit-Reset` at 0 (plan 0013). On a 429 it retries, honouring
  `Retry-After`.
- **Knobs.**
  - `fetch.pipelines.since` shortens the CI window.
  - `fetch.approvals=false` saves one request per MR.
  - `gled pull --only mrs,issues` syncs only those groups.
  - `api.concurrency` caps parallelism (default 8).
