# Plan 0007: M5 — Documents: render and parse

- Status: Done
- Milestone: M5 (plan 0001)
- Target version: 0.6.0
- Related ADRs: ADR-0002, ADR-0006, ADR-0007, ADR-0008

## Goal

After `gled pull`, the workspace contains editable files. MRs go in `mrs/active|closed/`, issues
in `issues/open|closed/`, wiki pages in `wiki/`, and project labels and milestones in
`labels.yaml` and `milestones.yaml`, in the format of ADR-0007. gled can parse these files back
into the same model, with precise errors. `gled mr new` and `gled issue new` scaffold new files.
Files with local edits are never overwritten; three-way merge comes in M6.

## Key decisions

Covered by ADR-0007 and ADR-0008. Implementation details picked here:

- **Front matter.**
  - Rendered by gled itself, not serde serialization, for stable key order, flow-style lists and
    hint comments (`# opened | closed | merged`, `# read-only`).
  - Parsed with `serde-saphyr` into `deny_unknown_fields` structs; errors carry line and column.
  - A string scalar is written plain only when it is unambiguous. Otherwise it is double-quoted
    with JSON escapes, which is valid YAML. Property tests check the round trip.
- **Section markers.** Text between markers belongs to the preceding segment. Pure-decoration
  segments (`gled:discussions`, `gled:comments`, a thread's heading line) are ignored on parse,
  except the `[x]` checkbox.

  ```
  <description>
  <!-- gled:discussions -->
  ## Discussions
  <!-- gled:thread id=<discussion id> resolvable=true -->
  ### [ ] bob · 2026-10-19 14:02 · src/login.rs:42
  <!-- gled:note id=5511 author=bob -->
  body
  <!-- gled:reply -->
  (reply text)
  <!-- gled:comments -->
  ## New comment
  <!-- gled:new -->
  (new comment text; repeat the marker for several)
  ```

- **Escaping.** A body line that starts with spaces followed by `<!-- gled:` gets one more leading
  space on render, and loses one on parse. The round trip is exact.
- **Normalization.** `\r\n` becomes `\n`. Leading and trailing blank lines of every text segment
  are trimmed.
- **System notes.** Hidden unless `render.system_notes=true`; when shown, marked `system=true` and
  read-only. A discussion that contains only system notes is omitted.
- **Draft.** Prefixes `Draft:`, `[Draft]` and `(Draft)` (case-insensitive) are stripped from the
  title shown in the file. `draft: true` restores the `Draft: ` prefix on push.
- **Meta.**
  - MR: format, id, author, source_branch, sha, detailed_merge_status, has_conflicts, latest
    pipeline for the head sha (id, status), approvals, user_notes_count, created/updated/merged/
    closed timestamps, merged_by, closed_by, web_url, reference.
  - Issue: format, id, author, issue_type, timestamps, closed_by, user_notes_count, web_url,
    reference.
- **Paths.** `<iid>-<slug>.md`, where the slug is lowercase ASCII alphanumerics and `-`, at most 50
  characters, taken from the title without its draft prefix. The filename is fixed at the first
  render; state changes move the file between directories. Wiki paths are `wiki/<slug>.<ext>`
  (md, rdoc, adoc, org), and a slug with unsafe segments is skipped with a warning.
- **Materialization** runs at the end of every project pull, as the `files` group. Per document:
  - no index row: write the file
  - file missing, or its hash matches the index: render and write (moving it if the directory
    changed)
  - file modified: leave it alone and report it ("merge comes with M6")
  - gone on the server: remove the file if it is unmodified, otherwise keep it and report it

  `labels.yaml` and `milestones.yaml` hold project-level entries in project workspaces and the
  group's own entries in group roots.
- **Hash.** blake3 of the written bytes, stored in `docs.hash`. The base model, `Document` as JSON,
  goes in `docs.base`.

## Design

- `src/doc/mod.rs`: `Document`, `Kind`, `Thread`, `Note`, `ParseError`, `render()` and `parse()`.
- `src/doc/yaml.rs`: scalar quoting and value rendering.
- `src/doc/markers.rs`: marker lexing, escaping and trimming helpers.
- `src/doc/build.rs`: builds a `Document` from DB rows (MR or issue raw JSON, discussions,
  pipelines, approvals).
- `src/doc/lists.rs`: `labels.yaml` and `milestones.yaml` (model, render, parse).
- `src/doc/wiki.rs`: format-to-extension mapping and path safety.
- `src/files/mod.rs`: `materialize(ws, store, opts) -> FilesReport`, plus the `docs` index access
  in `src/store/docs.rs`.
- `src/cli/mr.rs` and `src/cli/issue.rs`: `new [TITLE]` writes a scaffold to
  `mrs/new/<slug>.md` or `issues/new/<slug>.md`.
- `docs/format.md`: the user-facing spec.

## Tests

- Unit tests: scalar quoting, marker escaping, draft prefix handling, slugs, and parse errors (bad
  YAML with its line number, an unknown key, a missing front matter, an unclosed front matter).
- Property tests: `parse(render(doc)) == doc` for random documents. Titles and labels use tricky
  characters; bodies contain marker-like lines, `---`, headings and unicode.
- Snapshot tests (insta): MR 1 and issue 1 rendered from the captured fixtures, plus labels.yaml
  and milestones.yaml.
- Integration tests: a pull materializes the expected tree from the fixtures. A second pull leaves
  modified files untouched and reports them. A remote state change moves an unmodified file.
  `mr new` and `issue new` create scaffolds that parse.

## Acceptance criteria

- [x] fmt, clippy and tests are green, and e2e pull materializes files.
- [x] Round-trip property tests pass.
- [x] `docs/format.md` is written.
- [x] Version 0.6.0, with a changelog entry, README and AGENTS template updated.
