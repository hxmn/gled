-- Analysis views: the stable SQL contract for `gled sql` and reports (ADR-0006, plan 0011).
-- Change them only additively; document every column in docs/schema.md (generated).

CREATE VIEW v_merge_requests AS
SELECT
    m.iid,
    m.title,
    m.state,
    m.draft,
    a.username AS author,
    m.source_branch,
    m.target_branch,
    ms.title AS milestone,
    (SELECT group_concat(label, ',') FROM (SELECT label FROM mr_labels l WHERE l.mr_id = m.id ORDER BY label)) AS labels,
    (SELECT group_concat(u.username, ',') FROM mr_assignees x JOIN users u ON u.id = x.user_id WHERE x.mr_id = m.id) AS assignees,
    (SELECT group_concat(u.username, ',') FROM mr_reviewers x JOIN users u ON u.id = x.user_id WHERE x.mr_id = m.id) AS reviewers,
    m.created_at,
    m.updated_at,
    m.merged_at,
    m.closed_at,
    mu.username AS merged_by,
    m.user_notes_count,
    m.detailed_merge_status,
    CASE WHEN m.merged_at IS NOT NULL
         THEN round((julianday(m.merged_at) - julianday(m.created_at)) * 24, 2) END AS hours_to_merge,
    m.web_url
FROM merge_requests m
LEFT JOIN users a ON a.id = m.author_id
LEFT JOIN users mu ON mu.id = m.merge_user_id
LEFT JOIN milestones ms ON ms.id = m.milestone_id
WHERE m.deleted_at IS NULL;

CREATE VIEW v_mr_flow AS
SELECT
    iid,
    state,
    author,
    created_at,
    first_review_at,
    merged_at,
    CASE WHEN first_review_at IS NOT NULL
         THEN round((julianday(first_review_at) - julianday(created_at)) * 24, 2) END AS hours_to_first_review,
    CASE WHEN merged_at IS NOT NULL
         THEN round((julianday(merged_at) - julianday(created_at)) * 24, 2) END AS hours_to_merge,
    comments,
    reviewers
FROM (
    SELECT
        m.iid,
        m.state,
        a.username AS author,
        m.created_at,
        m.merged_at,
        (SELECT min(n.created_at) FROM notes n
          WHERE n.noteable_type = 'MergeRequest' AND n.noteable_iid = m.iid AND n.system = 0
            AND (m.author_id IS NULL OR n.author_id IS NOT m.author_id)) AS first_review_at,
        (SELECT count(*) FROM notes n
          WHERE n.noteable_type = 'MergeRequest' AND n.noteable_iid = m.iid AND n.system = 0) AS comments,
        (SELECT count(*) FROM mr_reviewers r WHERE r.mr_id = m.id) AS reviewers
    FROM merge_requests m
    LEFT JOIN users a ON a.id = m.author_id
    WHERE m.deleted_at IS NULL
);

CREATE VIEW v_issues AS
SELECT
    i.iid,
    i.title,
    i.state,
    i.issue_type,
    i.confidential,
    a.username AS author,
    ms.title AS milestone,
    (SELECT group_concat(label, ',') FROM (SELECT label FROM issue_labels l WHERE l.issue_id = i.id ORDER BY label)) AS labels,
    (SELECT group_concat(u.username, ',') FROM issue_assignees x JOIN users u ON u.id = x.user_id WHERE x.issue_id = i.id) AS assignees,
    i.created_at,
    i.updated_at,
    i.closed_at,
    i.due_date,
    i.weight,
    i.user_notes_count,
    CASE WHEN i.closed_at IS NOT NULL
         THEN round(julianday(i.closed_at) - julianday(i.created_at), 2)
         ELSE round(julianday('now') - julianday(i.created_at), 2) END AS age_days,
    i.web_url
FROM issues i
LEFT JOIN users a ON a.id = i.author_id
LEFT JOIN milestones ms ON ms.id = i.milestone_id
WHERE i.deleted_at IS NULL;

CREATE VIEW v_notes AS
SELECT
    n.id,
    n.noteable_type,
    n.noteable_iid,
    n.discussion_id,
    u.username AS author,
    n.system,
    n.internal,
    n.resolvable,
    n.resolved,
    n.created_at,
    n.updated_at,
    n.body
FROM notes n
LEFT JOIN users u ON u.id = n.author_id;

CREATE VIEW v_pipelines AS
SELECT
    p.id,
    p.iid,
    p.ref,
    p.sha,
    p.status,
    p.source,
    p.is_child,
    u.username AS user,
    p.created_at,
    p.started_at,
    p.finished_at,
    p.duration,
    p.queued_duration,
    (SELECT count(*) FROM jobs j WHERE j.pipeline_id = p.id AND j.kind = 'build') AS jobs,
    (SELECT count(*) FROM jobs j WHERE j.pipeline_id = p.id AND j.kind = 'build'
        AND j.status = 'failed' AND COALESCE(j.allow_failure, 0) = 0) AS failed_jobs,
    p.web_url
FROM pipelines p
LEFT JOIN users u ON u.id = p.user_id
WHERE p.deleted_at IS NULL;

CREATE VIEW v_jobs AS
SELECT
    j.id,
    j.pipeline_id,
    j.kind,
    j.name,
    j.stage,
    j.status,
    j.ref,
    p.sha,
    j.allow_failure,
    j.retried,
    j.failure_reason,
    j.created_at,
    j.started_at,
    j.finished_at,
    j.duration,
    j.queued_duration,
    u.username AS user,
    j.artifacts_size,
    j.artifacts_expire_at
FROM jobs j
LEFT JOIN pipelines p ON p.id = j.pipeline_id
LEFT JOIN users u ON u.id = j.user_id;

CREATE VIEW v_artifacts AS
SELECT
    a.job_id,
    j.name AS job,
    j.ref,
    j.pipeline_id,
    a.file_type,
    a.filename,
    a.size,
    COALESCE(j.finished_at, j.created_at) AS created_at,
    j.artifacts_expire_at AS expire_at,
    round(julianday('now') - julianday(COALESCE(j.finished_at, j.created_at)), 2) AS age_days
FROM job_artifacts a
JOIN jobs j ON j.id = a.job_id
WHERE a.file_type <> 'trace';

CREATE VIEW v_packages AS
SELECT
    p.id,
    p.name,
    p.version,
    p.package_type,
    p.status,
    p.created_at,
    p.size,
    (SELECT count(*) FROM package_files f WHERE f.package_id = p.id) AS files,
    round(julianday('now') - julianday(p.created_at), 2) AS age_days
FROM packages p;
