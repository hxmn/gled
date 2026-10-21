-- Core workspace tables (ADR-0006). Forward-only: never edit a released migration.

-- Workspace metadata: kind, entity, creating gled version, ...
CREATE TABLE meta (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

-- One row per GitLab host this workspace talks to (ADR-0003). `token` is set only for the `db`
-- backend; `backend` is one of db | keyring | hosts-file | inherit.
CREATE TABLE credentials (
    host        TEXT PRIMARY KEY NOT NULL,
    base_url    TEXT NOT NULL,
    backend     TEXT NOT NULL,
    token       TEXT,
    user_id     INTEGER,
    username    TEXT,
    scopes      TEXT,          -- JSON array
    expires_at  TEXT,
    verified_at TEXT
) STRICT;

-- Workspace-level config values, canonicalized text (see src/config/registry.rs).
CREATE TABLE config (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

-- Incremental sync watermarks per resource (e.g. "merge_requests").
CREATE TABLE sync_state (
    resource          TEXT PRIMARY KEY NOT NULL,
    watermark         TEXT,      -- max server updated_at seen (RFC 3339)
    last_sync_at      TEXT,
    last_reconcile_at TEXT
) STRICT;

-- Doc index: one row per materialized file (ADR-0006, ADR-0008).
CREATE TABLE docs (
    path              TEXT PRIMARY KEY NOT NULL, -- relative to the workspace root
    kind              TEXT NOT NULL,             -- mr | issue | wiki | labels | milestones
    key               TEXT NOT NULL,             -- iid or slug
    base              TEXT NOT NULL,             -- base model as JSON
    hash              TEXT NOT NULL,             -- blake3 of the text last written
    remote_updated_at TEXT,
    UNIQUE (kind, key)
) STRICT;

-- Audit trail of every server-changing operation (ADR-0009).
CREATE TABLE oplog (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    at      TEXT NOT NULL,
    command TEXT NOT NULL,
    entity  TEXT NOT NULL,
    request TEXT NOT NULL,
    result  TEXT NOT NULL
) STRICT;
