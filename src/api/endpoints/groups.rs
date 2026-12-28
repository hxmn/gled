//! Groups. <https://docs.gitlab.com/api/groups/>

use serde_json::Value;

use crate::api::models::{Group, typed};
use crate::api::{ApiError, Client, Pager, Request, Result, encode};

#[derive(Debug, Clone)]
pub struct GroupWithRaw {
    pub group: Group,
    pub raw: Value,
}

/// `GET /groups/:id` by numeric id or full path (without projects).
/// <https://docs.gitlab.com/api/groups/#retrieve-a-group>
pub async fn get(client: &Client, id_or_path: &str) -> Result<GroupWithRaw> {
    let path = format!("groups/{}", encode(id_or_path));
    let raw = client
        .send(&Request::get(path.clone()).query("with_projects", "false"))
        .await?
        .body;
    let group = typed(&raw).map_err(|message| ApiError::Decode {
        method: "GET".into(),
        url: path,
        message,
    })?;
    Ok(GroupWithRaw { group, raw })
}

/// `GET /groups/:id/projects` including subgroups, excluding projects shared into the group.
/// <https://docs.gitlab.com/api/groups/#list-projects>
pub fn projects(client: &Client, group_id: u64, archived: Option<bool>) -> Pager {
    let mut req = Request::get(format!("groups/{group_id}/projects"))
        .query("include_subgroups", "true")
        .query("with_shared", "false")
        .query("order_by", "id")
        .query("sort", "asc");
    if let Some(a) = archived {
        req = req.query("archived", a);
    }
    client.pager(req)
}
