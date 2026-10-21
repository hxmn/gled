# ADR-0011: Testing strategy

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

gled talks to a remote server, renders and parses a custom file format, and merges edits three
ways. The owner will test it in other environments and file problems as new tasks. Docker is
available on the development machine.

## Decision

**Layers (the default suite is `cargo test`, offline and fast):**

1. **Unit tests**, inline `#[cfg(test)]`, covering:
   - parsing (front matter, markers, durations, changelog)
   - the merge rules, as a table of base/local/remote cases
   - config resolution, the credential resolution order, pagination header parsing, retry policy
2. **Property tests** (`proptest`) for document round-trips: `parse(render(m)) == m`, plus marker
   escaping.
3. **Snapshot tests** (`insta`) for rendered files, `status`/`diff`/push-plan output, and `--json`
   output.
4. **Integration tests** (`tests/`):
   - run the real `gled` binary (`assert_cmd`) against a `wiremock` server serving JSON fixtures in
     `tests/fixtures/gitlab/<area>/…`
   - the fixtures are **captured from a real GitLab 18.x container** with a capture script, and
     then trimmed
   - they assert DB contents, files written and the requests made (method, path, body)
5. **E2E tests** (opt-in: `GLED_E2E=1 cargo test --test e2e -- --ignored --test-threads=1`):
   - `scripts/e2e-gitlab.sh up|seed|down|capture` manages a `gitlab/gitlab-ce:18.x` container
     (about 4–8 GB RAM and a few minutes to boot) and creates an admin PAT via `gitlab-rails runner`
   - it seeds a group with projects, MRs, issues, threads, wiki pages, pipelines, artifacts and
     packages
   - scenarios: init (single and recursive) → pull → edit → status → push → pull, conflicts,
     remove, plus checking undocumented behaviour (for example whether a new note bumps the
     parent's `updated_at`)
   - the container is reused between runs; `down` removes it

**Rules:**

- Every feature ships with tests at the lowest layer that can prove it. Bugs get a regression test
  first.
- Tests never touch a real GitLab instance other than the local e2e container.
- Interactive prompts are thin wrappers over pure functions. Tests exercise the non-interactive
  flags (`--no-input`).
- CI runs fmt, clippy (`-D warnings`), `cargo test` on Linux and macOS, and `cargo deny check`
  (advisories and licenses). E2E is manual or nightly, and optional.

## Consequences

- Fixtures captured from a real server catch API-shape mistakes that examples copied from the docs
  would miss.
- E2E needs a lot of resources, so it stays opt-in.

## Alternatives considered

- Mocks only. Rejected: undocumented API behaviour would only show up in the owner's environments.
- E2E against an external instance. Rejected: it depends on outside infrastructure. It can be added
  later with `GLED_E2E_URL` and `GLED_E2E_TOKEN`.
