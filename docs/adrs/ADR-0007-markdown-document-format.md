# ADR-0007: Markdown document format

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

MRs and issues are stored as markdown files that people and agents can edit: content, metadata
(labels, milestone, assignees, reviewers, …) and comments. gled has to parse them back into a model
reliably, diff that model against the last-synced base, and render it again without losing local
edits. The format spec in full goes in `docs/format.md` (written in M5). This ADR fixes its shape.

## Decision

### File naming and placement

- **MRs and issues.** `<iid>-<slug>.md`. The slug comes from the title when the file is first
  written and **never changes** afterwards, so filenames stay stable. Identity comes from `iid` in
  the front matter. Files move between state folders (`mrs/active` ↔ `mrs/closed`,
  `issues/open` ↔ `issues/closed`) when the state changes.
- **New drafts.** Files in `mrs/new/` and `issues/new/` have no `iid`. After a successful push, gled
  moves them to their canonical path.
- **Wiki pages.** A wiki page is stored as its raw content, with no front matter, at
  `wiki/<slug>.<ext>`.
  - The extension follows the page format: `md`, `adoc`, `org` or `rdoc`.
  - The title is kept in the DB. For new pages it is derived from the file name.
  - A move or rename is treated as delete + create, and the push plan shows it that way.
- **Labels and milestones.** `labels.yaml` and `milestones.yaml` are YAML lists keyed by the
  read-only `id`. An entry without `id` is created on push. A removed entry is deleted, which needs
  confirmation (ADR-0009).
- **Text.** UTF-8 and LF line endings on write. CRLF is accepted on read and normalized.

### MR / issue file structure

```markdown
---
iid: 123
title: Add login page          # without the "Draft:" prefix
state: opened                  # MR: opened | closed | merged   issue: opened | closed
draft: false                   # MR only; becomes the "Draft:" title prefix on push
target_branch: main            # MR only
labels: [frontend, "priority::high"]
milestone: v1.4                # milestone title; null = none
assignees: [alice]             # usernames, without @
reviewers: [bob, carol]        # MR only
squash: false                  # MR only
remove_source_branch: true     # MR only
confidential: false            # issue only
due_date: null                 # issue only
weight: null                   # issue only, EE
discussion_locked: false
meta:                          # read-only; local edits are ignored with a warning
  format: 1
  id: 98765
  author: dave
  source_branch: feat/login
  sha: 3f2e1a9…
  detailed_merge_status: mergeable
  pipeline: {id: 98123, status: success}
  approvals: {approved_by: [bob], required: 1}
  created_at: 2026-10-01T09:12:44Z
  updated_at: 2026-10-20T14:02:11Z
  merged_at: null
  web_url: https://gl.example.com/acme/web/-/merge_requests/123
---

Description markdown (the body) runs up to the discussions marker.

<!-- gled:discussions -->
## Discussions

<!-- gled:thread id=7f3a2c… resolvable=true -->
### [ ] bob · 2026-10-19 · src/login.rs:42
<!-- gled:note id=5511 author=bob -->
Should this be async?
<!-- gled:note id=5520 author=dave -->
Good point, will change.
<!-- gled:reply -->

## New comment
<!-- gled:new -->
```

### Rules

- **YAML.** Front matter is YAML, parsed with `serde-saphyr` (ADR-0013).
- **Field types.**
  - Unknown top-level keys are an error, so a typo such as `lables:` fails loudly.
  - `iid` and everything under `meta` are read-only.
  - Users are usernames. Milestones are titles: project milestones first, then ancestor-group
    milestones; an ambiguous title is an error.
- **Draft.** The GitLab API has no draft write parameter. `draft: true` makes push add the
  `Draft: ` title prefix, and `false` removes it. The `title` field never contains the prefix.
- **Markers.**
  - Markers are HTML comments that **start in column 0** and match `^<!-- gled:<kind>( k=v)* -->$`.
    They are invisible in rendered markdown.
  - Note bodies may contain any markdown, headings included. Only markers delimit sections.
  - On render, any body line that starts with `<!-- gled:` is escaped by prefixing a space.
- **Threads.**
  - A `gled:thread` marker is followed by a generated heading. `[ ]` or `[x]` in that heading is the
    resolved state, and it can be edited only on resolvable threads.
  - For diff notes the heading shows `path:line`.
  - Starting new diff notes from a file is not supported in v1.
- **Comment editing.**
  - Text under `gled:reply` becomes a reply in that thread.
  - Text under a `gled:new` marker becomes a new top-level comment. Repeat the marker to add several.
  - Editing a note whose author is the token user edits that note on the server. Edits to other
    people's notes are ignored with a warning and restored on the next pull.
  - Deleting a note's text never deletes it on the server. The CLI does that.
- **System notes.** Not rendered by default (`render.system_notes=false`). They are always in the DB.
- **Quick actions.** Lines in a description or comment that start with `/` (for example `/merge`,
  `/assign`) run as GitLab quick actions on push. The push plan flags such lines.
- **Normalization.** GitLab normalizes saved bodies: it strips `\r` and trailing whitespace and
  removes quick actions. gled compares normalized text and always re-reads entities after a push to
  refresh the base.
- **Versioning.** `meta.format` is the format version. A future breaking change bumps it, and gled
  migrates the file on the next pull.

## Consequences

- Files render cleanly in any markdown viewer, and editing them needs no tooling.
- The parser needs careful round-trip testing (`parse(render(x)) == x`, with property tests).

## Alternatives considered

- TOML front matter. Rejected: less familiar, weaker editor support.
- A pure markdown header with no front matter. Rejected: fragile to parse.
- Marking sections with headings instead of comment markers. Rejected: users write headings inside
  comments, which would break parsing.
