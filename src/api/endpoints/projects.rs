//! Projects. <https://docs.gitlab.com/api/projects/>

use serde_json::Value;

use crate::api::models::{Project, typed};
use crate::api::{ApiError, Client, Pager, Request, Result, encode};

/// A project with its raw JSON.
#[derive(Debug, Clone)]
pub struct ProjectWithRaw {
    pub project: Project,
    pub raw: Value,
}

pub(crate) fn decode_project(raw: Value, url: &str) -> Result<ProjectWithRaw> {
    let project = typed(&raw).map_err(|message| ApiError::Decode {
        method: "GET".into(),
        url: url.into(),
        message,
    })?;
    Ok(ProjectWithRaw { project, raw })
}

/// `GET /projects/:id` by numeric id or full path.
/// <https://docs.gitlab.com/api/projects/#retrieve-a-project>
pub async fn get(client: &Client, id_or_path: &str) -> Result<ProjectWithRaw> {
    let path = format!("projects/{}", encode(id_or_path));
    let raw = client.send(&Request::get(path.clone())).await?.body;
    decode_project(raw, &path)
}

/// Filters for [`list`].
#[derive(Debug, Clone, Default)]
pub struct ListQuery {
    pub membership: bool,
    pub search: Option<String>,
    /// `Some(false)`: only active projects.
    pub archived: Option<bool>,
    /// Keyset pagination ordered by id (for instance-wide listing).
    pub keyset: bool,
}

/// `GET /projects`. <https://docs.gitlab.com/api/projects/#list-all-projects>
pub fn list(client: &Client, query: &ListQuery) -> Pager {
    let mut req = Request::get("projects");
    if query.membership {
        req = req.query("membership", "true");
    }
    if let Some(s) = &query.search {
        req = req.query("search", s).query("search_namespaces", "true");
    }
    if let Some(a) = query.archived {
        req = req.query("archived", a);
    }
    req = if query.keyset {
        req.query("pagination", "keyset")
            .query("order_by", "id")
            .query("sort", "asc")
    } else {
        req.query("order_by", "last_activity_at")
            .query("sort", "desc")
    };
    client.pager(req)
}

/// Decode a page of raw project objects.
pub fn decode_all(raw: Vec<Value>) -> Result<Vec<ProjectWithRaw>> {
    raw.into_iter()
        .map(|r| decode_project(r, "projects"))
        .collect()
}
