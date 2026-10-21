# ADR-0002: Workspace layout, discovery and nesting

- Status: Accepted
- Date: 2026-10-21
- Deciders: hxmn

## Context

A gled directory is associated with exactly one GitLab entity (normally a project). `gled init` can
also set up a whole group or instance recursively. Users edit markdown files in that directory, and
gled needs a private place for its database and internal state.

## Decision

**Workspace kinds.** A *workspace* is a directory that contains `.gled/`. There are three kinds:

| Kind | Created by | Holds |
|------|------------|-------|
| project | `gled init --project <path>` (default) | All data for one project, plus editable files |
| group | `gled init --group <path>` | Group-level data (group labels, milestones, epics, members), the project index, shared credentials and config |
| instance | `gled init --instance` | Instance info, the group/project index, users (admin tokens only), shared credentials and config |

**Project workspace layout.**

```
<project>/
├── .gled/
│   ├── gled.db          # SQLite: credentials (db backend), config, synced data, doc index
│   ├── .gitignore       # "*" so the workspace can sit in a git repo without leaking the DB/token
│   ├── backups/         # timestamped copies of local files before pull rewrote them
│   ├── blobs/           # artifact/package downloads (only when fetch.* flags are on)
│   └── logs/            # per-command debug logs, tokens redacted
├── mrs/
│   ├── active/<iid>-<slug>.md   # opened (incl. draft)
│   ├── closed/<iid>-<slug>.md   # merged + closed
│   └── new/*.md                 # local drafts that `gled push` will create
├── issues/
│   ├── open/<iid>-<slug>.md
│   ├── closed/<iid>-<slug>.md
│   └── new/*.md
├── wiki/<slug>.<ext>    # raw page content; path mirrors the wiki slug
├── labels.yaml          # project labels (editable)
└── milestones.yaml      # project milestones (editable)
```

CI/CD data, branches, tags, releases, users, packages and other metadata live only in the DB.

**Recursive layout.** Group and instance workspaces mirror the namespace tree. Each descendant
project is a subdirectory at its path relative to the root, and each has its own `.gled/`. A group
root also has its own `labels.yaml` and `milestones.yaml` for group-level labels and milestones. The
instance root mirrors full namespace paths. Group and user namespace paths are unique per instance,
so they never collide.

```
acme/                  # group workspace
├── .gled/gled.db
├── labels.yaml        # group labels
├── backend/api/       # project workspace (.gled/ inside)
└── web/               # project workspace
```

**Discovery.** Like git, every command walks up from the current directory (or from `-C <dir>`) to
the nearest `.gled/`. That workspace is the *current workspace*. gled keeps walking up to collect
*ancestor workspaces*, which supply inherited credentials and config (ADR-0003, config inheritance
in the roadmap).

**Recursion.** Running `pull`, `status`, `push`, `remove`, `report` or `sql` in a group or instance
workspace acts on every descendant project workspace (in parallel where safe) and aggregates the
output. `pull` at the root also finds new projects and initializes them.

**Permissions.** `.gled/` is created with mode 0700 and `gled.db` with 0600 (Unix).

## Consequences

- Users can run gled from any subdirectory.
- Each project workspace is self-contained and can be copied around, except for inherited
  credentials.
- Group-wide analysis has to aggregate across many DBs; there is no single shared DB.

## Alternatives considered

- A visible `gled.db` at the workspace root. Rejected: it clutters the workspace and invites
  accidental commits.
- A flat directory per project (`acme--backend--api`). Rejected: the hierarchy is lost.
- A mirrored tree whose root holds only an index. Rejected: group labels, milestones and epics would
  not be captured.
