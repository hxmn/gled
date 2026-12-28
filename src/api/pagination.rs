//! Offset and keyset pagination (<https://docs.gitlab.com/api/rest/#pagination>).
//!
//! The next page comes from `x-next-page` (offset) or `Link: <...>; rel="next"` (keyset and
//! offset). `x-total` is never relied on: GitLab omits it above 10,000 results.

use serde_json::Value;
use url::Url;

use super::{ApiError, Client, Request, Result};

pub struct Pager {
    client: Client,
    next: Option<Request>,
    pages: u32,
}

impl Pager {
    pub(crate) fn new(client: Client, mut request: Request) -> Self {
        if !request.has_query("per_page") {
            request.set_query("per_page", "100".into());
        }
        Self {
            client,
            next: Some(request),
            pages: 0,
        }
    }

    /// Pages fetched so far.
    pub fn pages(&self) -> u32 {
        self.pages
    }

    /// Fetch the next page; `None` when there are no more.
    pub async fn next_page(&mut self) -> Result<Option<Vec<Value>>> {
        let Some(req) = self.next.take() else {
            return Ok(None);
        };
        let resp = self.client.send(&req).await?;
        self.pages += 1;
        let next_page = resp
            .header("x-next-page")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let link_next = resp.header("link").and_then(next_link);
        let items = match resp.body {
            Value::Array(items) => items,
            Value::Null => Vec::new(),
            other => {
                return Err(ApiError::Decode {
                    method: req.method.to_string(),
                    url: resp.url.to_string(),
                    message: format!(
                        "expected a JSON array, got {}",
                        other.to_string().chars().take(80).collect::<String>()
                    ),
                });
            }
        };

        self.next = match (next_page, link_next) {
            _ if items.is_empty() => None,
            (Some(page), _) => {
                let mut r = req.clone();
                r.set_query("page", page);
                Some(r)
            }
            (None, Some(url)) => Url::parse(&url)
                .ok()
                .map(|u| Request::absolute(req.method.clone(), u)),
            (None, None) => None,
        };
        Ok(Some(items))
    }

    /// Fetch all remaining pages.
    pub async fn all(mut self) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        while let Some(page) = self.next_page().await? {
            out.extend(page);
        }
        Ok(out)
    }
}

/// Extract the `rel="next"` target from a `Link` header.
pub fn next_link(header: &str) -> Option<String> {
    header.split(',').find_map(|part| {
        let mut segs = part.split(';');
        let target = segs.next()?.trim();
        let is_next = segs.any(|s| {
            let s = s.trim();
            s == "rel=\"next\"" || s == "rel=next"
        });
        (is_next && target.starts_with('<') && target.ends_with('>'))
            .then(|| target[1..target.len() - 1].to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_link_header() {
        let h = r#"<https://gl/api/v4/projects?page=1&per_page=3>; rel="prev", <https://gl/api/v4/projects?id_after=42&per_page=3>; rel="next", <https://gl/api/v4/projects?page=1>; rel="first""#;
        assert_eq!(
            next_link(h).as_deref(),
            Some("https://gl/api/v4/projects?id_after=42&per_page=3")
        );
        assert_eq!(next_link(r#"<https://gl/x>; rel="first""#), None);
    }
}
