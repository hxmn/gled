//! Endpoints used by `gled push` (and single-item reads used for freshness checks).

use serde_json::Value;

use crate::api::{Request, encode};

/// `merge_requests` or `issues`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noteable {
    MergeRequest,
    Issue,
}

impl Noteable {
    pub fn path(self) -> &'static str {
        match self {
            Noteable::MergeRequest => "merge_requests",
            Noteable::Issue => "issues",
        }
    }
}

/// Whose labels/milestones: a project or a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Project(u64),
    Group(u64),
}

impl Owner {
    fn prefix(self) -> String {
        match self {
            Owner::Project(id) => format!("projects/{id}"),
            Owner::Group(id) => format!("groups/{id}"),
        }
    }
}

/// <https://docs.gitlab.com/api/merge_requests/#retrieve-a-merge-request> /
/// <https://docs.gitlab.com/api/issues/#retrieve-a-project-issue>
pub fn get_item(project_id: u64, kind: Noteable, iid: i64) -> Request {
    Request::get(format!("projects/{project_id}/{}/{iid}", kind.path()))
}

/// <https://docs.gitlab.com/api/merge_requests/#update-a-merge-request> /
/// <https://docs.gitlab.com/api/issues/#edit-an-issue>
pub fn update_item(project_id: u64, kind: Noteable, iid: i64, body: Value) -> Request {
    Request::put(format!("projects/{project_id}/{}/{iid}", kind.path())).json(body)
}

/// <https://docs.gitlab.com/api/merge_requests/#create-mr> /
/// <https://docs.gitlab.com/api/issues/#new-issue>
pub fn create_item(project_id: u64, kind: Noteable, body: Value) -> Request {
    Request::post(format!("projects/{project_id}/{}", kind.path())).json(body)
}

/// New top-level comment. <https://docs.gitlab.com/api/notes/#create-new-merge-request-note>
pub fn create_note(project_id: u64, kind: Noteable, iid: i64, body: &str) -> Request {
    Request::post(format!("projects/{project_id}/{}/{iid}/notes", kind.path()))
        .json(serde_json::json!({ "body": body }))
}

/// Reply to a thread.
/// <https://docs.gitlab.com/api/discussions/#add-note-to-existing-merge-request-thread>
pub fn reply(project_id: u64, kind: Noteable, iid: i64, discussion: &str, body: &str) -> Request {
    Request::post(format!(
        "projects/{project_id}/{}/{iid}/discussions/{}/notes",
        kind.path(),
        encode(discussion)
    ))
    .json(serde_json::json!({ "body": body }))
}

/// Edit a note in a thread.
/// <https://docs.gitlab.com/api/discussions/#modify-an-existing-merge-request-thread-note>
pub fn edit_note(
    project_id: u64,
    kind: Noteable,
    iid: i64,
    discussion: &str,
    note: i64,
    body: &str,
) -> Request {
    Request::put(format!(
        "projects/{project_id}/{}/{iid}/discussions/{}/notes/{note}",
        kind.path(),
        encode(discussion)
    ))
    .json(serde_json::json!({ "body": body }))
}

/// <https://docs.gitlab.com/api/discussions/#list-project-merge-request-discussion-items>
pub fn discussions(project_id: u64, kind: Noteable, iid: i64) -> Request {
    Request::get(format!(
        "projects/{project_id}/{}/{iid}/discussions",
        kind.path()
    ))
}

/// <https://docs.gitlab.com/api/discussions/#resolve-a-merge-request-thread>
pub fn resolve(project_id: u64, iid: i64, discussion: &str, resolved: bool) -> Request {
    Request::put(format!(
        "projects/{project_id}/merge_requests/{iid}/discussions/{}",
        encode(discussion)
    ))
    .query("resolved", resolved)
}

/// Merge, guarded by the head `sha` (409 if the branch moved).
/// <https://docs.gitlab.com/api/merge_requests/#merge-a-merge-request>
pub fn merge(project_id: u64, iid: i64, body: Value) -> Request {
    Request::put(format!("projects/{project_id}/merge_requests/{iid}/merge")).json(body)
}

/// <https://docs.gitlab.com/api/wikis/#retrieve-a-wiki-page>
pub fn wiki_get(project_id: u64, slug: &str) -> Request {
    Request::get(format!("projects/{project_id}/wikis/{}", encode(slug)))
}

/// <https://docs.gitlab.com/api/wikis/#create-a-new-wiki-page>
pub fn wiki_create(project_id: u64, title: &str, format: &str, content: &str) -> Request {
    Request::post(format!("projects/{project_id}/wikis"))
        .json(serde_json::json!({ "title": title, "format": format, "content": content }))
}

/// <https://docs.gitlab.com/api/wikis/#update-an-existing-wiki-page>
pub fn wiki_update(project_id: u64, slug: &str, content: &str) -> Request {
    Request::put(format!("projects/{project_id}/wikis/{}", encode(slug)))
        .json(serde_json::json!({ "content": content }))
}

/// <https://docs.gitlab.com/api/wikis/#delete-a-wiki-page>
pub fn wiki_delete(project_id: u64, slug: &str) -> Request {
    Request::delete(format!("projects/{project_id}/wikis/{}", encode(slug)))
}

/// <https://docs.gitlab.com/api/labels/#create-a-new-label> /
/// <https://docs.gitlab.com/api/group_labels/#create-a-new-group-label>
pub fn label_create(owner: Owner, body: Value) -> Request {
    Request::post(format!("{}/labels", owner.prefix())).json(body)
}

/// <https://docs.gitlab.com/api/labels/#edit-an-existing-label>
pub fn label_update(owner: Owner, id: i64, body: Value) -> Request {
    Request::put(format!("{}/labels/{id}", owner.prefix())).json(body)
}

/// <https://docs.gitlab.com/api/labels/#delete-a-label>
pub fn label_delete(owner: Owner, id: i64) -> Request {
    Request::delete(format!("{}/labels/{id}", owner.prefix()))
}

/// <https://docs.gitlab.com/api/labels/#list-labels>
pub fn labels_list(owner: Owner) -> Request {
    match owner {
        Owner::Project(_) => Request::get(format!("{}/labels", owner.prefix()))
            .query("include_ancestor_groups", "true"),
        Owner::Group(_) => {
            Request::get(format!("{}/labels", owner.prefix())).query("only_group_labels", "true")
        }
    }
}

/// <https://docs.gitlab.com/api/milestones/#create-new-milestone>
pub fn milestone_create(owner: Owner, body: Value) -> Request {
    Request::post(format!("{}/milestones", owner.prefix())).json(body)
}

/// <https://docs.gitlab.com/api/milestones/#edit-milestone>
pub fn milestone_update(owner: Owner, id: i64, body: Value) -> Request {
    Request::put(format!("{}/milestones/{id}", owner.prefix())).json(body)
}

/// <https://docs.gitlab.com/api/milestones/#delete-project-milestone>
pub fn milestone_delete(owner: Owner, id: i64) -> Request {
    Request::delete(format!("{}/milestones/{id}", owner.prefix()))
}

/// <https://docs.gitlab.com/api/milestones/#list-project-milestones>
pub fn milestones_list(owner: Owner) -> Request {
    match owner {
        Owner::Project(_) => Request::get(format!("{}/milestones", owner.prefix()))
            .query("include_ancestors", "true"),
        Owner::Group(_) => Request::get(format!("{}/milestones", owner.prefix())),
    }
}

/// Exact username lookup. <https://docs.gitlab.com/api/users/#list-users>
pub fn user_by_username(username: &str) -> Request {
    Request::get("users").query("username", username)
}

/// All jobs of a project, newest first (keyset). <https://docs.gitlab.com/api/jobs/#list-project-jobs>
pub fn project_jobs(project_id: u64) -> Request {
    Request::get(format!("projects/{project_id}/jobs"))
        .query("pagination", "keyset")
        .query("order_by", "id")
        .query("sort", "desc")
}

/// Delete a job's artifacts (keeps the log). <https://docs.gitlab.com/api/job_artifacts/#delete-job-artifacts>
pub fn delete_job_artifacts(project_id: u64, job_id: i64) -> Request {
    Request::delete(format!("projects/{project_id}/jobs/{job_id}/artifacts"))
}

/// <https://docs.gitlab.com/api/packages/#delete-a-project-package>
pub fn delete_package(project_id: u64, package_id: i64) -> Request {
    Request::delete(format!("projects/{project_id}/packages/{package_id}"))
}

/// <https://docs.gitlab.com/api/packages/#for-a-project>
///
/// Without `status`, GitLab returns only `default`, `deprecated` and `error` packages; versionless
/// packages need `include_versionless=true`.
pub fn packages(
    project_id: u64,
    package_type: Option<&str>,
    status: Option<&str>,
    include_versionless: bool,
) -> Request {
    let mut r = Request::get(format!("projects/{project_id}/packages"))
        .query("order_by", "created_at")
        .query("sort", "desc");
    if let Some(t) = package_type {
        r = r.query("package_type", t);
    }
    if let Some(st) = status {
        r = r.query("status", st);
    }
    if include_versionless {
        r = r.query("include_versionless", "true");
    }
    r
}
