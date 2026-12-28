# ADR-0001: Record architecture decisions

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

gled is built mostly by coding agents (Claude Code, Codex) across many sessions. Decisions made in
one session must survive into the next, and the owner wants to be asked about key decisions before
code is written.

## Decision

- Architecture decisions live in `docs/adrs/NNNN-<slug>.md` using the template in `docs/adrs/README.md`.
- Implementation plans live in `docs/plans/NNNN-<slug>.md`. Every task gets a plan before any code is
  written (see `AGENTS.md` → Workflow).
- If a plan hits a key decision that no accepted ADR covers, the agent asks the owner first and
  records the answer as a new ADR.
- ADRs are append-only. A changed decision gets a new ADR that supersedes the old one.

## Consequences

- Agents read `docs/adrs/README.md` to get the binding constraints before they plan.
- Some overhead per decision, which is acceptable because the decisions are durable.

## Alternatives considered

- Keeping decisions only in plans. Rejected: plans are task-scoped, so decisions get lost.
