//! List endpoints used by `gled pull`. Each builder returns a [`Request`] for [`Client::pager`]
//! (or [`Client::send`]); the doc link is the official page it implements.
//!
//! [`Client::pager`]: crate::api::Client::pager
//! [`Client::send`]: crate::api::Client::send

use crate::api::{Request, encode};

fn project_path(project_id: u64, rest: &str) -> String {
    format!("projects/{project_id}/{rest}")
}

/// <https://docs.gitlab.com/api/project_members/#list-all-members-of-a-group-or-project-including-inherited-and-invited-members>
pub fn members_all(project_id: u64) -> Request {
    Request::get(project_path(project_id, "members/all"))
}

/// <https://docs.gitlab.com/api/labels/#list-labels>
pub fn labels(project_id: u64) -> Request {
    Request::get(project_path(project_id, "labels")).query("include_ancestor_groups", "true")
}

/// <https://docs.gitlab.com/api/milestones/#list-project-milestones>
pub fn milestones(project_id: u64) -> Request {
    Request::get(project_path(project_id, "milestones")).query("include_ancestors", "true")
}

/// <https://docs.gitlab.com/api/branches/#list-repository-branches>
pub fn branches(project_id: u64) -> Request {
    Request::get(project_path(project_id, "repository/branches"))
}

/// <https://docs.gitlab.com/api/tags/#list-project-repository-tags>
pub fn tags(project_id: u64) -> Request {
    Request::get(project_path(project_id, "repository/tags"))
}

/// <https://docs.gitlab.com/api/protected_branches/#list-protected-branches>
pub fn protected_branches(project_id: u64) -> Request {
    Request::get(project_path(project_id, "protected_branches"))
}

/// <https://docs.gitlab.com/api/protected_tags/#list-protected-tags>
pub fn protected_tags(project_id: u64) -> Request {
    Request::get(project_path(project_id, "protected_tags"))
}

/// <https://docs.gitlab.com/api/releases/#list-releases>
pub fn releases(project_id: u64) -> Request {
    Request::get(project_path(project_id, "releases"))
}

/// <https://docs.gitlab.com/api/wikis/#list-wiki-pages>
pub fn wikis(project_id: u64) -> Request {
    Request::get(project_path(project_id, "wikis")).query("with_content", "1")
}

/// <https://docs.gitlab.com/api/merge_requests/#list-project-merge-requests>
pub fn merge_requests(project_id: u64, state: &str, updated_after: Option<&str>) -> Request {
    let mut r = Request::get(project_path(project_id, "merge_requests"))
        .query("state", state)
        .query("scope", "all")
        .query("order_by", "updated_at")
        .query("sort", "asc");
    if let Some(t) = updated_after {
        r = r.query("updated_after", t);
    }
    r
}

/// All MR iids (lightweight, for reconcile).
/// <https://docs.gitlab.com/api/merge_requests/#list-project-merge-requests>
pub fn merge_request_ids(project_id: u64) -> Request {
    Request::get(project_path(project_id, "merge_requests"))
        .query("state", "all")
        .query("scope", "all")
        .query("view", "simple")
        .query("order_by", "created_at")
        .query("sort", "asc")
}

/// <https://docs.gitlab.com/api/discussions/#list-project-merge-request-discussion-items>
pub fn mr_discussions(project_id: u64, iid: i64) -> Request {
    Request::get(project_path(
        project_id,
        &format!("merge_requests/{iid}/discussions"),
    ))
}

/// <https://docs.gitlab.com/api/merge_request_approvals/#retrieve-approval-state-for-a-merge-request>
pub fn mr_approvals(project_id: u64, iid: i64) -> Request {
    Request::get(project_path(
        project_id,
        &format!("merge_requests/{iid}/approvals"),
    ))
}

/// <https://docs.gitlab.com/api/issues/#list-project-issues>
pub fn issues(project_id: u64, state: &str, updated_after: Option<&str>) -> Request {
    let mut r = Request::get(project_path(project_id, "issues"))
        .query("scope", "all")
        .query("order_by", "updated_at")
        .query("sort", "asc");
    if state != "all" {
        r = r.query("state", state);
    }
    if let Some(t) = updated_after {
        r = r.query("updated_after", t);
    }
    r
}

/// <https://docs.gitlab.com/api/discussions/#list-project-issue-discussion-items>
pub fn issue_discussions(project_id: u64, iid: i64) -> Request {
    Request::get(project_path(
        project_id,
        &format!("issues/{iid}/discussions"),
    ))
}

/// Comment events since a date (day granularity, exclusive). ADR-0015.
/// <https://docs.gitlab.com/api/events/#list-a-projects-visible-events>
pub fn comment_events(project_id: u64, after: &str) -> Request {
    Request::get(project_path(project_id, "events"))
        .query("action", "commented")
        .query("after", after)
}

/// `kind`: `label`, `state` or `milestone`; `noteable`: `merge_requests` or `issues`.
/// <https://docs.gitlab.com/api/resource_label_events/>
pub fn resource_events(project_id: u64, noteable: &str, iid: i64, kind: &str) -> Request {
    Request::get(project_path(
        project_id,
        &format!("{noteable}/{iid}/resource_{kind}_events"),
    ))
}

/// Pipelines updated after a time; `child` lists child pipelines (excluded by default).
/// <https://docs.gitlab.com/api/pipelines/#list-project-pipelines>
pub fn pipelines(project_id: u64, updated_after: Option<&str>, child: bool) -> Request {
    let mut r = Request::get(project_path(project_id, "pipelines"))
        .query("order_by", "updated_at")
        .query("sort", "asc");
    if let Some(t) = updated_after {
        r = r.query("updated_after", t);
    }
    if child {
        r = r.query("source", "parent_pipeline");
    }
    r
}

/// All jobs of a project, newest first (`gled list --remote`). Pass `scope[]` for one status.
/// <https://docs.gitlab.com/api/jobs/#list-project-jobs>
pub fn project_jobs(project_id: u64) -> Request {
    Request::get(project_path(project_id, "jobs"))
}

/// <https://docs.gitlab.com/api/pipelines/#retrieve-a-single-pipeline>
pub fn pipeline(project_id: u64, id: i64) -> Request {
    Request::get(project_path(project_id, &format!("pipelines/{id}")))
}

/// <https://docs.gitlab.com/api/jobs/#list-pipeline-jobs>
pub fn pipeline_jobs(project_id: u64, id: i64) -> Request {
    Request::get(project_path(project_id, &format!("pipelines/{id}/jobs")))
        .query("include_retried", "true")
}

/// Trigger jobs: `trigger_jobs` on GitLab 19.2+, `bridges` before (deprecated in 19.2).
/// <https://docs.gitlab.com/api/jobs/#list-pipeline-trigger-jobs>
pub fn pipeline_trigger_jobs(project_id: u64, id: i64, use_trigger_jobs: bool) -> Request {
    let route = if use_trigger_jobs {
        "trigger_jobs"
    } else {
        "bridges"
    };
    Request::get(project_path(project_id, &format!("pipelines/{id}/{route}")))
}

/// <https://docs.gitlab.com/api/environments/#list-environments>
pub fn environments(project_id: u64) -> Request {
    Request::get(project_path(project_id, "environments"))
}

/// `updated_after` requires `order_by=updated_at`.
/// <https://docs.gitlab.com/api/deployments/#list-project-deployments>
pub fn deployments(project_id: u64, updated_after: Option<&str>) -> Request {
    let mut r = Request::get(project_path(project_id, "deployments"))
        .query("order_by", "updated_at")
        .query("sort", "asc");
    if let Some(t) = updated_after {
        r = r.query("updated_after", t);
    }
    r
}

/// <https://docs.gitlab.com/api/pipeline_schedules/#list-all-pipeline-schedules>
pub fn schedules(project_id: u64) -> Request {
    Request::get(project_path(project_id, "pipeline_schedules"))
}

/// <https://docs.gitlab.com/api/project_level_variables/#list-project-variables>
pub fn variables(project_id: u64) -> Request {
    Request::get(project_path(project_id, "variables"))
}

/// <https://docs.gitlab.com/api/packages/#for-a-project>
pub fn packages(project_id: u64) -> Request {
    Request::get(project_path(project_id, "packages"))
        .query("order_by", "created_at")
        .query("sort", "asc")
}

/// <https://docs.gitlab.com/api/packages/#list-package-files>
pub fn package_files(project_id: u64, package_id: i64) -> Request {
    Request::get(project_path(
        project_id,
        &format!("packages/{package_id}/package_files"),
    ))
}

/// <https://docs.gitlab.com/api/job_artifacts/#download-the-artifacts-archive>
pub fn job_artifacts_archive(project_id: u64, job_id: i64) -> Request {
    Request::get(project_path(
        project_id,
        &format!("jobs/{job_id}/artifacts"),
    ))
}

/// <https://docs.gitlab.com/user/packages/generic_packages/#download-a-package-file>
pub fn generic_package_file(project_id: u64, name: &str, version: &str, file: &str) -> Request {
    Request::get(project_path(
        project_id,
        &format!(
            "packages/generic/{}/{}/{}",
            encode(name),
            encode(version),
            encode(file)
        ),
    ))
}

/// <https://docs.gitlab.com/api/group_labels/#list-group-labels>
pub fn group_labels(group_id: u64) -> Request {
    Request::get(format!("groups/{group_id}/labels")).query("only_group_labels", "true")
}

/// <https://docs.gitlab.com/api/group_milestones/#list-group-milestones>
pub fn group_milestones(group_id: u64) -> Request {
    Request::get(format!("groups/{group_id}/milestones"))
}

/// <https://docs.gitlab.com/api/group_members/#list-all-members-of-a-group-or-project-including-inherited-and-invited-members>
pub fn group_members_all(group_id: u64) -> Request {
    Request::get(format!("groups/{group_id}/members/all"))
}

/// Premium; deprecated but frozen in REST (see docs/specs/SPEC-0001-gitlab-api.md).
/// <https://docs.gitlab.com/api/epics/#list-epics-for-a-group>
pub fn group_epics(group_id: u64) -> Request {
    Request::get(format!("groups/{group_id}/epics"))
        .query("order_by", "updated_at")
        .query("sort", "asc")
}

/// Keyset listing of all users (admin, instance workspace with `fetch.users=all`).
/// <https://docs.gitlab.com/api/users/#list-users>
pub fn users_all() -> Request {
    Request::get("users")
        .query("pagination", "keyset")
        .query("order_by", "id")
        .query("sort", "asc")
}
