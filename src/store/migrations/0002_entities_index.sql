-- Entity metadata written by `gled init` (plan 0005).

-- The project a project workspace mirrors (single row).
CREATE TABLE project (
    id                  INTEGER PRIMARY KEY NOT NULL,
    path_with_namespace TEXT NOT NULL,
    name                TEXT NOT NULL,
    default_branch      TEXT,
    web_url             TEXT,
    archived            INTEGER NOT NULL DEFAULT 0,
    visibility          TEXT,
    raw                 TEXT NOT NULL,
    synced_at           TEXT NOT NULL
) STRICT;

-- The group a group workspace mirrors (single row).
CREATE TABLE group_info (
    id        INTEGER PRIMARY KEY NOT NULL,
    full_path TEXT NOT NULL,
    name      TEXT NOT NULL,
    web_url   TEXT,
    raw       TEXT NOT NULL,
    synced_at TEXT NOT NULL
) STRICT;

-- Projects under a group/instance workspace and where their workspaces live.
CREATE TABLE projects_index (
    id                  INTEGER PRIMARY KEY NOT NULL,
    path_with_namespace TEXT NOT NULL UNIQUE,
    local_dir           TEXT NOT NULL,        -- relative to the root workspace
    archived            INTEGER NOT NULL DEFAULT 0,
    raw                 TEXT NOT NULL,
    synced_at           TEXT NOT NULL
) STRICT;
