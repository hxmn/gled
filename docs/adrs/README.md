# Architecture Decision Records

Each ADR records one decision: the context, what was decided, what follows from it, and the
alternatives that were rejected. ADRs are immutable once accepted. To change a decision, write a new
ADR that supersedes the old one and set the old one's status to `Superseded by ADR-NNNN`.

| ADR | Title | Status |
|-----|-------|--------|
| [ADR-0001](ADR-0001-record-architecture-decisions.md) | Record architecture decisions | Accepted (amended by 0020) |
| [ADR-0002](ADR-0002-workspace-layout.md) | Workspace layout, discovery and nesting | Accepted |
| [ADR-0003](ADR-0003-credential-storage.md) | Credential storage | Accepted |
| [ADR-0004](ADR-0004-supported-gitlab-versions.md) | Supported GitLab versions and editions | Accepted |
| [ADR-0005](ADR-0005-gitlab-api-client.md) | Custom thin GitLab REST v4 client | Accepted |
| [ADR-0006](ADR-0006-local-data-model.md) | Local data model and fetch scope | Accepted |
| [ADR-0007](ADR-0007-markdown-document-format.md) | Markdown document format | Accepted |
| [ADR-0008](ADR-0008-sync-merge-conflicts.md) | Sync, three-way merge and conflicts | Accepted |
| [ADR-0009](ADR-0009-remote-mutation-safety.md) | Safety of commands that change the server | Accepted |
| [ADR-0010](ADR-0010-versioning-and-changelog.md) | Versioning and changelog | Accepted |
| [ADR-0011](ADR-0011-testing-strategy.md) | Testing strategy | Accepted (amended by 0020) |
| [ADR-0012](ADR-0012-platforms-distribution-license.md) | Platforms, distribution and license | Accepted |
| [ADR-0013](ADR-0013-dependency-policy.md) | Dependency selection and policy | Accepted |
| [ADR-0014](ADR-0014-bearer-token-header.md) | Send the token as `Authorization: Bearer` (amends 0005) | Accepted |
| [ADR-0015](ADR-0015-discussion-sync.md) | How discussions are kept in sync (refines 0008) | Accepted |
| [ADR-0016](ADR-0016-follow-live-monitor.md) | `gled follow`, a live activity monitor | Accepted |
| [ADR-0017](ADR-0017-unified-list-command.md) | A unified `gled list` command | Accepted |
| [ADR-0018](ADR-0018-remove-packages-scope-and-ref.md) | `gled remove packages --all` and `--ref` | Accepted (amended by 0019) |
| [ADR-0019](ADR-0019-remove-pending-and-missing-packages.md) | Packages that are already being deleted or gone (amends 0018) | Accepted |
| [ADR-0020](ADR-0020-engineering-conventions.md) | Adopt the engineering conventions (amends 0001 and 0011) | Accepted |
| [ADR-0021](ADR-0021-small-decisions.md) | Small implementation decisions (grows over time) | Accepted |

## Template

```markdown
# ADR-NNNN: <title>

- Status: Proposed | Accepted | Superseded by ADR-NNNN
- Date: YYYY-MM-DD
- Deciders: <who>

## Context
<What forces are at play? What problem needs a decision?>

## Decision
<What we do. Be specific enough that an implementer can follow it.>

## Consequences
<What becomes easier or harder. Follow-up work.>

## Alternatives considered
<Options rejected and why.>
```
