# gled file format (format version 1)

`gled pull` writes editable files into the workspace. You (or a coding agent) edit them, and
`gled push` sends the changes to GitLab. This page is the reference for those files. The design is
recorded in [ADR-0007](adrs/ADR-0007-markdown-document-format.md).

## Layout

```
mrs/active/<iid>-<slug>.md     open merge requests (drafts included)
mrs/closed/<iid>-<slug>.md     merged and closed merge requests
mrs/new/*.md                   merge requests to create (`gled mr new`)
issues/open/<iid>-<slug>.md
issues/closed/<iid>-<slug>.md
issues/new/*.md                issues to create (`gled issue new`)
wiki/<slug>.<md|adoc|org|rdoc> wiki pages, raw content
labels.yaml                    project labels (group labels in group roots)
milestones.yaml                project milestones (group milestones in group roots)
.gled/                         gled's database and state; never edit
```

- **Filenames.** A filename never changes once written. When an MR or issue changes state, its file
  moves between `active`/`closed` (or `open`/`closed`).
- **Line endings and encoding.** Files are UTF-8 with LF line endings. CRLF is accepted when gled
  reads a file.

## MR and issue files

A file has three parts: YAML front matter, the description, and the discussions. A complete
example:

```markdown
---
iid: 1
title: Add login page
state: opened  # opened | closed | merged
draft: false
target_branch: main
labels: [frontend, priority::high]
milestone: v1.0  # milestone title
assignees: [root]  # usernames
reviewers: [root]
squash: false
remove_source_branch: true
discussion_locked: false
meta:  # read-only, set by GitLab
  format: 1
  id: 1
  author: root
  source_branch: feature/login
  sha: 7ab26938fe459bc7773d253b754897ea53d2d480
  pipeline: {id: 2, status: pending}
  updated_at: 2026-10-21T21:04:24.608Z
  web_url: https://gitlab.example.com/acme/web/-/merge_requests/1
---

Implements the login page.

<!-- gled:discussions -->
## Discussions

<!-- gled:thread id=05a0aa49b339508621d0d36016558c1d666fe2e7 resolvable=true -->
### [ ] root · 2026-10-21 21:04

<!-- gled:note id=3 author=root -->
Should this be async?

<!-- gled:reply -->

<!-- gled:comments -->
## New comment

<!-- gled:new -->
```

### Front matter fields

| Field | MR | Issue | Notes |
|-------|----|-------|-------|
| `iid` | ✓ | ✓ | Read-only identity. Absent in `new/` files. |
| `title` | ✓ | ✓ | For MRs, the title without the `Draft:` prefix. |
| `state` | `opened` \| `closed` \| `merged` | `opened` \| `closed` | `merged` merges the MR on push (needs `--allow-merge` when non-interactive). |
| `draft` | ✓ | | `true` adds the `Draft: ` prefix on push; `false` removes it. |
| `source_branch` | new files only | | For existing MRs it is shown in `meta`. |
| `target_branch` | ✓ | | |
| `labels` | ✓ | ✓ | Label names. Unknown names are created by GitLab (push warns first). |
| `milestone` | ✓ | ✓ | Milestone title, or `null`. |
| `assignees` | ✓ | ✓ | Usernames, without `@`. |
| `reviewers` | ✓ | | Usernames. |
| `squash`, `remove_source_branch` | ✓ | | |
| `confidential`, `due_date` (`YYYY-MM-DD`), `weight` | | ✓ | `weight` needs a licensed EE instance. |
| `discussion_locked` | ✓ | ✓ | |
| `meta` | ✓ | ✓ | Read-only. Edits are ignored with a warning. |
| `conflicts` | ✓ | ✓ | Written by `pull` when your edits conflict with remote changes. Resolve, then delete the block. |

**Syntax rules:**
- Unknown keys are errors, so a typo such as `lables:` is reported with its line number.
- Lists may be written `[a, b]`, as YAML block lists, or as a comma-separated string.
- Quote values that contain `: `, start with a special character, or look like numbers or
  booleans: `title: "Fix: crash"`, `milestone: "2.0"`.

### Description

Everything between the front matter and the first `<!-- gled:` marker is the description, in
GitLab markdown. Blank lines at the start and end are ignored.

### Discussions and comments

Markers are HTML comments that start in column 0. They are invisible when the markdown is rendered.

| Marker | Meaning | What you can edit |
|--------|---------|-------------------|
| `<!-- gled:discussions -->` | Start of the discussion section | Nothing (the heading is decoration) |
| `<!-- gled:thread id=… resolvable=… -->` | A thread; the next `###` line is its heading | The `[ ]` / `[x]` checkbox of resolvable threads: resolve or unresolve on push |
| `<!-- gled:note id=… author=… -->` | One comment | Only your own comments, which are updated on push. Edits to other people's comments are ignored with a warning. Deleting the text never deletes a comment. |
| `<!-- gled:reply -->` | Reply slot of a thread | Text here becomes a reply to the thread on push |
| `<!-- gled:comments -->` | Start of the new-comment section | Nothing |
| `<!-- gled:new -->` | A new top-level comment | Text here becomes a new comment. Repeat the marker for several. |

**Other rules:**
- **System notes** ("added label X") are hidden unless `render.system_notes=true`. They are always
  in the database.
- **Diff comments** show `path:line` in the thread heading. New diff comments cannot be started
  from a file.
- **Marker-like lines inside text.** A line in a body that starts with `<!-- gled:` is written with
  one extra leading space, which gled removes again when it reads the file.
- **Quick actions.** Lines starting with `/` (for example `/merge`, `/assign @bob`) are GitLab quick
  actions and run when GitLab saves the text. `gled push` warns about them (see
  `push.quick_actions`).

## What push does with your edits

`gled push` turns the differences between each file and its last-pulled version into API calls:

| Edit | API call |
|------|----------|
| Front matter fields | One update: `add_labels`/`remove_labels`, assignee/reviewer ids, `milestone_id`, `state_event` (`close`/`reopen`), the title with the `Draft: ` prefix when `draft: true` |
| `state: merged` | Merge, guarded by the head commit (`sha`). Needs confirmation. |
| Description | Part of the update |
| Your own comment's text | Edit of that comment |
| Text under `<!-- gled:reply -->` | Reply in the thread |
| Text under `<!-- gled:new -->` | New comment |
| `[ ]` ↔ `[x]` | Resolve or unresolve the thread (MRs only) |
| A new file in `mrs/new/` or `issues/new/` | Create it; the file then moves to its normal location |
| Wiki file added, changed or deleted | Create, update or delete the page (deletion needs confirmation) |
| `labels.yaml` / `milestones.yaml` entries | Create, update or delete (deletion needs confirmation) |

- **Staleness.** An item that changed on GitLab since your last pull is skipped. Pull first, then
  push again.
- **Afterwards.** Files are rebuilt from the server's data. Anything that failed stays in the file
  for the next push.

## New MRs and issues

`gled mr new "Title" --source feat/x [--target main]` and `gled issue new "Title"` write a scaffold
into `mrs/new/` or `issues/new/`. Fill it in and run `gled push`. After the item is created, its file
moves to the normal location under its new iid.

## Wiki pages

Wiki files contain the page content exactly, with no front matter. The path mirrors the wiki slug
(`wiki/docs/setup.md` is the page `docs/setup`), and the extension gives the format.
- To **create** a page, add a file.
- To **delete** a page, delete the file. Push asks for confirmation.
- A **rename** is treated as delete plus create.

## labels.yaml and milestones.yaml

```yaml
- id: 1
  name: frontend
  color: "#428BCA"
  description: null
  priority: null
```

```yaml
- id: 1
  title: v1.0
  description: First release
  state: active     # active | closed
  start_date: null
  due_date: 2027-01-31
```

- **Edit** an entry to update it.
- **Add** an entry without `id` to create it.
- **Remove** an entry to delete it. Deletions need confirmation (`--allow-delete` when
  non-interactive).
- `id` is read-only. Quote colours: `"#428BCA"`.

## How pull treats your edits

- **Unmodified files** are rewritten from the server data.
- **Locally edited files** are merged with the remote changes
  ([ADR-0008](adrs/ADR-0008-sync-merge-conflicts.md)):
  - Fields changed on only one side merge on their own.
  - Label, assignee and reviewer lists combine both sides.
  - Text is merged line by line.
  - Your pending replies, new comments and resolve toggles are kept.
  - The previous version of the file is saved under `.gled/backups/<timestamp>/`.
- **Conflicts** happen when both sides changed the same field or the same lines:
  - A conflicting **field** goes into a `conflicts:` block, for example
    `milestone: {local: v1.4, remote: v1.5}`. The file keeps your value; set the field to what you
    want, then delete the block.
  - Conflicting **text** gets markers:

    ```
    <<<<<<< local
    your lines
    =======
    their lines
    >>>>>>> remote
    ```

    Keep what you want and remove the markers.
  - `gled status` shows such files as `C`, and `gled push` refuses them until they are resolved.
- **labels.yaml and milestones.yaml** changed on both sides are not merged automatically. Use
  `gled diff` to compare, and `gled restore` to discard your side.
- **Files that do not parse** are left untouched (`!` in `gled status`).
- **Items deleted on the server** have their files removed, unless you edited them.
