# Architecture Decision Records

Each ADR records one decision: the context, what was decided, what follows from it, and the
alternatives that were rejected. ADRs are immutable once accepted. To change a decision, write a new
ADR that supersedes the old one and set the old one's status to `Superseded by ADR-NNNN`.

| ADR | Title | Status |
|-----|-------|--------|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions | Accepted |
| [0002](0002-workspace-layout.md) | Workspace layout, discovery and nesting | Accepted |
| [0003](0003-credential-storage.md) | Credential storage | Accepted |
| [0004](0004-supported-gitlab-versions.md) | Supported GitLab versions and editions | Accepted |
| [0005](0005-gitlab-api-client.md) | Custom thin GitLab REST v4 client | Accepted |
| [0006](0006-local-data-model.md) | Local data model and fetch scope | Accepted |
| [0007](0007-markdown-document-format.md) | Markdown document format | Accepted |
| [0008](0008-sync-merge-conflicts.md) | Sync, three-way merge and conflicts | Accepted |
| [0009](0009-remote-mutation-safety.md) | Safety of commands that change the server | Accepted |
| [0010](0010-versioning-and-changelog.md) | Versioning and changelog | Accepted |
| [0011](0011-testing-strategy.md) | Testing strategy | Accepted |
| [0012](0012-platforms-distribution-license.md) | Platforms, distribution and license | Accepted |
| [0013](0013-dependency-policy.md) | Dependency selection and policy | Accepted |
| [0014](0014-bearer-token-header.md) | Send the token as `Authorization: Bearer` (amends 0005) | Accepted |
| [0015](0015-discussion-sync.md) | How discussions are kept in sync (refines 0008) | Accepted |
| [0016](0016-follow-live-monitor.md) | `gled follow`, a live activity monitor | Accepted |
| [0017](0017-unified-list-command.md) | A unified `gled list` command | Accepted |
| [0018](0018-remove-packages-scope-and-ref.md) | `gled remove packages --all` and `--ref` | Accepted (amended by 0019) |
| [0019](0019-remove-pending-and-missing-packages.md) | Packages that are already being deleted or gone (amends 0018) | Accepted |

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
