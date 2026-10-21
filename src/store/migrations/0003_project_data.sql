-- Synced GitLab data (ADR-0006, plan 0006). Every entity keeps the API object in `raw`.
-- Timestamps are RFC 3339 text as returned by GitLab.

CREATE TABLE users (
    id        INTEGER PRIMARY KEY NOT NULL,
    username  TEXT NOT NULL,
    name      TEXT,
    state     TEXT,
    web_url   TEXT,
    raw       TEXT NOT NULL,
    synced_at TEXT NOT NULL
) STRICT;
CREATE INDEX users_username ON users (username);

CREATE TABLE members (
    user_id      INTEGER PRIMARY KEY NOT NULL,
    access_level INTEGER NOT NULL,
    expires_at   TEXT,
    raw          TEXT NOT NULL,
    synced_at    TEXT NOT NULL
) STRICT;

CREATE TABLE labels (
    id          INTEGER PRIMARY KEY NOT NULL,
    name        TEXT NOT NULL,
    color       TEXT,
    description TEXT,
    priority    INTEGER,
    is_project_label INTEGER NOT NULL DEFAULT 1,
    raw         TEXT NOT NULL,
    synced_at   TEXT NOT NULL
) STRICT;

CREATE TABLE milestones (
    id          INTEGER PRIMARY KEY NOT NULL,
    iid         INTEGER,
    project_id  INTEGER,
    group_id    INTEGER,
    title       TEXT NOT NULL,
    description TEXT,
    state       TEXT,
    start_date  TEXT,
    due_date    TEXT,
    created_at  TEXT,
    updated_at  TEXT,
    raw         TEXT NOT NULL,
    synced_at   TEXT NOT NULL
) STRICT;

CREATE TABLE merge_requests (
    id                    INTEGER PRIMARY KEY NOT NULL,
    iid                   INTEGER NOT NULL UNIQUE,
    title                 TEXT NOT NULL,
    state                 TEXT NOT NULL,
    draft                 INTEGER NOT NULL DEFAULT 0,
    author_id             INTEGER,
    source_branch         TEXT,
    target_branch         TEXT,
    milestone_id          INTEGER,
    sha                   TEXT,
    merge_commit_sha      TEXT,
    squash_commit_sha     TEXT,
    detailed_merge_status TEXT,
    user_notes_count      INTEGER,
    created_at            TEXT,
    updated_at            TEXT,
    merged_at             TEXT,
    closed_at             TEXT,
    merge_user_id         INTEGER,
    web_url               TEXT,
    raw                   TEXT NOT NULL,
    synced_at             TEXT NOT NULL,
    discussions_synced_at TEXT,
    deleted_at            TEXT
) STRICT;
CREATE INDEX merge_requests_state ON merge_requests (state);
CREATE INDEX merge_requests_updated ON merge_requests (updated_at);

CREATE TABLE mr_labels (
    mr_id INTEGER NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    PRIMARY KEY (mr_id, label)
) STRICT;
CREATE TABLE mr_assignees (
    mr_id   INTEGER NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL,
    PRIMARY KEY (mr_id, user_id)
) STRICT;
CREATE TABLE mr_reviewers (
    mr_id   INTEGER NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    user_id INTEGER NOT NULL,
    PRIMARY KEY (mr_id, user_id)
) STRICT;

CREATE TABLE mr_approvals (
    mr_id       INTEGER PRIMARY KEY NOT NULL REFERENCES merge_requests (id) ON DELETE CASCADE,
    approved    INTEGER,
    approved_by TEXT,   -- JSON array of usernames
    raw         TEXT NOT NULL,
    synced_at   TEXT NOT NULL
) STRICT;

CREATE TABLE issues (
    id                    INTEGER PRIMARY KEY NOT NULL,
    iid                   INTEGER NOT NULL UNIQUE,
    title                 TEXT NOT NULL,
    state                 TEXT NOT NULL,
    issue_type            TEXT,
    confidential          INTEGER NOT NULL DEFAULT 0,
    author_id             INTEGER,
    milestone_id          INTEGER,
    due_date              TEXT,
    weight                INTEGER,
    user_notes_count      INTEGER,
    created_at            TEXT,
    updated_at            TEXT,
    closed_at             TEXT,
    closed_by_id          INTEGER,
    web_url               TEXT,
    raw                   TEXT NOT NULL,
    synced_at             TEXT NOT NULL,
    discussions_synced_at TEXT,
    deleted_at            TEXT
) STRICT;
CREATE INDEX issues_state ON issues (state);

CREATE TABLE issue_labels (
    issue_id INTEGER NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    label    TEXT NOT NULL,
    PRIMARY KEY (issue_id, label)
) STRICT;
CREATE TABLE issue_assignees (
    issue_id INTEGER NOT NULL REFERENCES issues (id) ON DELETE CASCADE,
    user_id  INTEGER NOT NULL,
    PRIMARY KEY (issue_id, user_id)
) STRICT;

-- Threads of MRs and issues. noteable_type: MergeRequest | Issue.
CREATE TABLE discussions (
    id              TEXT PRIMARY KEY NOT NULL,
    noteable_type   TEXT NOT NULL,
    noteable_iid    INTEGER NOT NULL,
    individual_note INTEGER NOT NULL,
    position        INTEGER NOT NULL,   -- order within the noteable
    raw             TEXT NOT NULL,
    synced_at       TEXT NOT NULL
) STRICT;
CREATE INDEX discussions_noteable ON discussions (noteable_type, noteable_iid);

CREATE TABLE notes (
    id              INTEGER PRIMARY KEY NOT NULL,
    discussion_id   TEXT NOT NULL REFERENCES discussions (id) ON DELETE CASCADE,
    noteable_type   TEXT NOT NULL,
    noteable_iid    INTEGER NOT NULL,
    position        INTEGER NOT NULL,   -- order within the discussion
    author_id       INTEGER,
    body            TEXT NOT NULL,
    system          INTEGER NOT NULL DEFAULT 0,
    internal        INTEGER NOT NULL DEFAULT 0,
    type            TEXT,
    resolvable      INTEGER NOT NULL DEFAULT 0,
    resolved        INTEGER,
    resolved_by_id  INTEGER,
    created_at      TEXT,
    updated_at      TEXT,
    diff_position   TEXT,               -- JSON position of diff notes
    raw             TEXT NOT NULL,
    synced_at       TEXT NOT NULL
) STRICT;
CREATE INDEX notes_noteable ON notes (noteable_type, noteable_iid);

CREATE TABLE resource_events (
    kind          TEXT NOT NULL,        -- label | state | milestone
    id            INTEGER NOT NULL,
    noteable_type TEXT NOT NULL,
    noteable_iid  INTEGER NOT NULL,
    user_id       INTEGER,
    created_at    TEXT,
    raw           TEXT NOT NULL,
    PRIMARY KEY (kind, id)
) STRICT;

CREATE TABLE wiki_pages (
    slug      TEXT PRIMARY KEY NOT NULL,
    title     TEXT NOT NULL,
    format    TEXT NOT NULL,
    content   TEXT NOT NULL,
    raw       TEXT NOT NULL,
    synced_at TEXT NOT NULL
) STRICT;

CREATE TABLE branches (
    name        TEXT PRIMARY KEY NOT NULL,
    commit_sha  TEXT,
    commit_date TEXT,
    merged      INTEGER,
    protected   INTEGER,
    is_default  INTEGER,
    raw         TEXT NOT NULL,
    synced_at   TEXT NOT NULL
) STRICT;

CREATE TABLE tags (
    name       TEXT PRIMARY KEY NOT NULL,
    commit_sha TEXT,
    message    TEXT,
    protected  INTEGER,
    created_at TEXT,
    raw        TEXT NOT NULL,
    synced_at  TEXT NOT NULL
) STRICT;

CREATE TABLE protected_refs (
    kind      TEXT NOT NULL,             -- branch | tag
    name      TEXT NOT NULL,
    raw       TEXT NOT NULL,
    synced_at TEXT NOT NULL,
    PRIMARY KEY (kind, name)
) STRICT;

CREATE TABLE releases (
    tag_name    TEXT PRIMARY KEY NOT NULL,
    name        TEXT,
    description TEXT,
    author_id   INTEGER,
    created_at  TEXT,
    released_at TEXT,
    raw         TEXT NOT NULL,
    synced_at   TEXT NOT NULL
) STRICT;

CREATE TABLE pipelines (
    id              INTEGER PRIMARY KEY NOT NULL,
    iid             INTEGER,
    sha             TEXT,
    ref             TEXT,
    status          TEXT,
    source          TEXT,
    name            TEXT,
    user_id         INTEGER,
    created_at      TEXT,
    updated_at      TEXT,
    started_at      TEXT,
    finished_at     TEXT,
    duration        INTEGER,
    queued_duration REAL,
    is_child        INTEGER NOT NULL DEFAULT 0,
    web_url         TEXT,
    raw             TEXT NOT NULL,
    synced_at       TEXT NOT NULL,
    deleted_at      TEXT
) STRICT;
CREATE INDEX pipelines_ref ON pipelines (ref);
CREATE INDEX pipelines_created ON pipelines (created_at);

CREATE TABLE jobs (
    id                     INTEGER PRIMARY KEY NOT NULL,
    pipeline_id            INTEGER NOT NULL,
    kind                   TEXT NOT NULL DEFAULT 'build', -- build | bridge
    name                   TEXT NOT NULL,
    stage                  TEXT,
    status                 TEXT,
    ref                    TEXT,
    tag                    INTEGER,
    allow_failure          INTEGER,
    retried                INTEGER,
    failure_reason         TEXT,
    created_at             TEXT,
    started_at             TEXT,
    finished_at            TEXT,
    erased_at              TEXT,
    duration               REAL,
    queued_duration        REAL,
    runner_id              INTEGER,
    user_id                INTEGER,
    artifacts_size         INTEGER,      -- sum of artifact file sizes (bytes)
    artifacts_expire_at    TEXT,
    downstream_pipeline_id INTEGER,
    raw                    TEXT NOT NULL,
    synced_at              TEXT NOT NULL
) STRICT;
CREATE INDEX jobs_pipeline ON jobs (pipeline_id);
CREATE INDEX jobs_name ON jobs (name);

CREATE TABLE job_artifacts (
    job_id      INTEGER NOT NULL REFERENCES jobs (id) ON DELETE CASCADE,
    file_type   TEXT NOT NULL,
    filename    TEXT NOT NULL,
    file_format TEXT,
    size        INTEGER,
    PRIMARY KEY (job_id, file_type, filename)
) STRICT;

CREATE TABLE pipeline_schedules (
    id            INTEGER PRIMARY KEY NOT NULL,
    description   TEXT,
    ref           TEXT,
    cron          TEXT,
    cron_timezone TEXT,
    active        INTEGER,
    next_run_at   TEXT,
    owner_id      INTEGER,
    raw           TEXT NOT NULL,
    synced_at     TEXT NOT NULL
) STRICT;

CREATE TABLE environments (
    id           INTEGER PRIMARY KEY NOT NULL,
    name         TEXT NOT NULL,
    state        TEXT,
    tier         TEXT,
    external_url TEXT,
    created_at   TEXT,
    updated_at   TEXT,
    raw          TEXT NOT NULL,
    synced_at    TEXT NOT NULL
) STRICT;

CREATE TABLE deployments (
    id               INTEGER PRIMARY KEY NOT NULL,
    iid              INTEGER,
    ref              TEXT,
    sha              TEXT,
    status           TEXT,
    environment_name TEXT,
    deployable_id    INTEGER,
    user_id          INTEGER,
    created_at       TEXT,
    updated_at       TEXT,
    finished_at      TEXT,
    raw              TEXT NOT NULL,
    synced_at        TEXT NOT NULL
) STRICT;

-- `value` is NULL unless fetch.ci_variable_values=true; `raw` never contains the value.
CREATE TABLE ci_variables (
    key               TEXT NOT NULL,
    environment_scope TEXT NOT NULL,
    variable_type     TEXT,
    protected         INTEGER,
    masked            INTEGER,
    hidden            INTEGER,
    raw_flag          INTEGER,
    description       TEXT,
    value             TEXT,
    raw               TEXT NOT NULL,
    synced_at         TEXT NOT NULL,
    PRIMARY KEY (key, environment_scope)
) STRICT;

CREATE TABLE packages (
    id           INTEGER PRIMARY KEY NOT NULL,
    name         TEXT NOT NULL,
    version      TEXT,
    package_type TEXT,
    status       TEXT,
    created_at   TEXT,
    size         INTEGER,     -- sum of package file sizes (bytes)
    raw          TEXT NOT NULL,
    synced_at    TEXT NOT NULL
) STRICT;

CREATE TABLE package_files (
    id          INTEGER PRIMARY KEY NOT NULL,
    package_id  INTEGER NOT NULL REFERENCES packages (id) ON DELETE CASCADE,
    file_name   TEXT NOT NULL,
    size        INTEGER,
    file_sha256 TEXT,
    created_at  TEXT,
    raw         TEXT NOT NULL,
    synced_at   TEXT NOT NULL
) STRICT;

CREATE TABLE epics (
    id         INTEGER PRIMARY KEY NOT NULL,
    iid        INTEGER,
    group_id   INTEGER,
    title      TEXT NOT NULL,
    state      TEXT,
    created_at TEXT,
    updated_at TEXT,
    raw        TEXT NOT NULL,
    synced_at  TEXT NOT NULL
) STRICT;

-- Downloaded artifacts/package files under .gled/blobs/.
CREATE TABLE blobs (
    kind          TEXT NOT NULL,   -- artifact | package_file
    ref_id        INTEGER NOT NULL,
    path          TEXT NOT NULL,   -- relative to .gled/blobs
    size          INTEGER NOT NULL,
    downloaded_at TEXT NOT NULL,
    PRIMARY KEY (kind, ref_id)
) STRICT;

-- EE/licensed feature availability detected at runtime (ADR-0004).
CREATE TABLE instance_features (
    feature    TEXT PRIMARY KEY NOT NULL,
    available  INTEGER NOT NULL,
    checked_at TEXT NOT NULL
) STRICT;
