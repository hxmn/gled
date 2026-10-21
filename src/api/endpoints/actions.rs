//! One-shot actions (MR/issue/CI) and single-item reads used by them.

use serde_json::{Value, json};

use crate::api::{Request, enc};

/// <https://docs.gitlab.com/api/merge_request_approvals/#approve-merge-request>
pub fn approve(pid: u64, iid: i64, sha: Option<&str>) -> Request {
    let body = match sha {
        Some(s) => json!({ "sha": s }),
        None => json!({}),
    };
    Request::post(format!("projects/{pid}/merge_requests/{iid}/approve")).json(body)
}

/// <https://docs.gitlab.com/api/merge_request_approvals/#unapprove-a-merge-request>
pub fn unapprove(pid: u64, iid: i64) -> Request {
    Request::post(format!("projects/{pid}/merge_requests/{iid}/unapprove"))
}

/// <https://docs.gitlab.com/api/merge_requests/#rebase-a-merge-request>
pub fn rebase(pid: u64, iid: i64) -> Request {
    Request::put(format!("projects/{pid}/merge_requests/{iid}/rebase"))
}

/// <https://docs.gitlab.com/api/branches/#get-single-repository-branch>
pub fn branch(pid: u64, name: &str) -> Request {
    Request::get(format!("projects/{pid}/repository/branches/{}", enc(name)))
}

/// <https://docs.gitlab.com/api/pipelines/#create-a-new-pipeline>
pub fn pipeline_create(pid: u64, git_ref: &str, vars: &[(String, String)]) -> Request {
    let variables: Vec<Value> = vars
        .iter()
        .map(|(k, v)| json!({"key": k, "value": v, "variable_type": "env_var"}))
        .collect();
    Request::post(format!("projects/{pid}/pipeline"))
        .json(json!({ "ref": git_ref, "variables": variables }))
}

/// <https://docs.gitlab.com/api/pipelines/#retry-jobs-in-a-pipeline>
pub fn pipeline_retry(pid: u64, id: i64) -> Request {
    Request::post(format!("projects/{pid}/pipelines/{id}/retry"))
}

/// <https://docs.gitlab.com/api/pipelines/#cancel-all-jobs-for-a-pipeline>
pub fn pipeline_cancel(pid: u64, id: i64) -> Request {
    Request::post(format!("projects/{pid}/pipelines/{id}/cancel"))
}

/// <https://docs.gitlab.com/api/jobs/#retry-a-job>
pub fn job_retry(pid: u64, id: i64) -> Request {
    Request::post(format!("projects/{pid}/jobs/{id}/retry"))
}

/// <https://docs.gitlab.com/api/jobs/#cancel-a-job>
pub fn job_cancel(pid: u64, id: i64) -> Request {
    Request::post(format!("projects/{pid}/jobs/{id}/cancel"))
}

/// <https://docs.gitlab.com/api/jobs/#retrieve-a-single-job>
pub fn job(pid: u64, id: i64) -> Request {
    Request::get(format!("projects/{pid}/jobs/{id}"))
}

/// Plain-text job log. <https://docs.gitlab.com/api/jobs/#retrieve-a-log-file>
pub fn job_trace(pid: u64, id: i64) -> Request {
    Request::get(format!("projects/{pid}/jobs/{id}/trace"))
}
