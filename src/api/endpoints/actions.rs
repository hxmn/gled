//! One-shot actions (MR/issue/CI) and single-item reads used by them.

use serde_json::{Value, json};

use crate::api::{Request, encode};

/// <https://docs.gitlab.com/api/merge_request_approvals/#approve-merge-request>
pub fn approve(project_id: u64, iid: i64, sha: Option<&str>) -> Request {
    let body = match sha {
        Some(s) => json!({ "sha": s }),
        None => json!({}),
    };
    Request::post(format!(
        "projects/{project_id}/merge_requests/{iid}/approve"
    ))
    .json(body)
}

/// <https://docs.gitlab.com/api/merge_request_approvals/#unapprove-a-merge-request>
pub fn unapprove(project_id: u64, iid: i64) -> Request {
    Request::post(format!(
        "projects/{project_id}/merge_requests/{iid}/unapprove"
    ))
}

/// <https://docs.gitlab.com/api/merge_requests/#rebase-a-merge-request>
pub fn rebase(project_id: u64, iid: i64) -> Request {
    Request::put(format!("projects/{project_id}/merge_requests/{iid}/rebase"))
}

/// <https://docs.gitlab.com/api/branches/#get-single-repository-branch>
pub fn branch(project_id: u64, name: &str) -> Request {
    Request::get(format!(
        "projects/{project_id}/repository/branches/{}",
        encode(name)
    ))
}

/// <https://docs.gitlab.com/api/pipelines/#create-a-new-pipeline>
pub fn pipeline_create(project_id: u64, git_ref: &str, pairs: &[(String, String)]) -> Request {
    let variables: Vec<Value> = pairs
        .iter()
        .map(|(k, v)| json!({"key": k, "value": v, "variable_type": "env_var"}))
        .collect();
    Request::post(format!("projects/{project_id}/pipeline"))
        .json(json!({ "ref": git_ref, "variables": variables }))
}

/// <https://docs.gitlab.com/api/pipelines/#retry-jobs-in-a-pipeline>
pub fn pipeline_retry(project_id: u64, id: i64) -> Request {
    Request::post(format!("projects/{project_id}/pipelines/{id}/retry"))
}

/// <https://docs.gitlab.com/api/pipelines/#cancel-all-jobs-for-a-pipeline>
pub fn pipeline_cancel(project_id: u64, id: i64) -> Request {
    Request::post(format!("projects/{project_id}/pipelines/{id}/cancel"))
}

/// <https://docs.gitlab.com/api/jobs/#retry-a-job>
pub fn job_retry(project_id: u64, id: i64) -> Request {
    Request::post(format!("projects/{project_id}/jobs/{id}/retry"))
}

/// <https://docs.gitlab.com/api/jobs/#cancel-a-job>
pub fn job_cancel(project_id: u64, id: i64) -> Request {
    Request::post(format!("projects/{project_id}/jobs/{id}/cancel"))
}

/// <https://docs.gitlab.com/api/jobs/#retrieve-a-single-job>
pub fn job(project_id: u64, id: i64) -> Request {
    Request::get(format!("projects/{project_id}/jobs/{id}"))
}

/// Plain-text job log. <https://docs.gitlab.com/api/jobs/#retrieve-a-log-file>
pub fn job_trace(project_id: u64, id: i64) -> Request {
    Request::get(format!("projects/{project_id}/jobs/{id}/trace"))
}
