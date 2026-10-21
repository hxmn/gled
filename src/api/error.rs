//! Typed GitLab API errors with actionable hints (ADR-0005).

use reqwest::StatusCode;
use serde_json::Value;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error(
        "{method} {url}: 401 {message}. The token is invalid, expired or revoked; run `gled auth login`"
    )]
    Unauthorized {
        method: String,
        url: String,
        message: String,
    },
    #[error("{method} {url}: 403 {message}. The token lacks a scope or your role is too low{}", scopes_hint(.scopes))]
    Forbidden {
        method: String,
        url: String,
        message: String,
        scopes: Option<String>,
    },
    #[error("{method} {url}: 404 {message}. It does not exist or the token cannot see it")]
    NotFound {
        method: String,
        url: String,
        message: String,
    },
    #[error("{method} {url}: {status}: {message}")]
    Status {
        method: String,
        url: String,
        status: StatusCode,
        message: String,
    },
    #[error(
        "{method} {url}: rate limited by GitLab (429) after {attempts} attempts; try again later or lower api.concurrency"
    )]
    RateLimited {
        method: String,
        url: String,
        attempts: u32,
    },
    #[error("{method} {url}: {message}{hint}")]
    Transport {
        method: String,
        url: String,
        message: String,
        hint: String,
        /// Kept for inspection; deliberately not a `#[source]` (the message already has it).
        cause: reqwest::Error,
    },
    #[error("{method} {url}: unexpected response: {message}")]
    Decode {
        method: String,
        url: String,
        message: String,
    },
    #[error("invalid GitLab URL {url:?}: {message}")]
    BadUrl { url: String, message: String },
    #[error("cannot read CA file {path}: {message}")]
    CaFile { path: String, message: String },
    #[error(
        "GitLab {found} is not supported; gled needs GitLab 18.0 or newer (set GLED_ALLOW_UNSUPPORTED=1 to try anyway)"
    )]
    UnsupportedVersion { found: String },
}

impl ApiError {
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            ApiError::Unauthorized { .. } => Some(StatusCode::UNAUTHORIZED),
            ApiError::Forbidden { .. } => Some(StatusCode::FORBIDDEN),
            ApiError::NotFound { .. } => Some(StatusCode::NOT_FOUND),
            ApiError::Status { status, .. } => Some(*status),
            ApiError::RateLimited { .. } => Some(StatusCode::TOO_MANY_REQUESTS),
            _ => None,
        }
    }

    pub fn is_not_found(&self) -> bool {
        matches!(self, ApiError::NotFound { .. })
    }

    /// Build the error for a non-success response.
    pub fn from_response(
        method: &str,
        url: &str,
        status: StatusCode,
        body: &Value,
        www_authenticate: Option<&str>,
    ) -> Self {
        let reason = status.canonical_reason().unwrap_or("request failed");
        let mut message = error_message(body).unwrap_or_else(|| reason.to_string());
        // GitLab often repeats the status ("404 Project Not Found"); keep only the new part.
        if let Some(rest) = message.strip_prefix(&format!("{} ", status.as_u16())) {
            message = rest.to_string();
        }
        let message = message.trim().trim_end_matches('.').to_string();
        let (method, url) = (method.to_string(), url.to_string());
        match status {
            StatusCode::UNAUTHORIZED => ApiError::Unauthorized {
                method,
                url,
                message,
            },
            StatusCode::FORBIDDEN => ApiError::Forbidden {
                method,
                url,
                message,
                scopes: www_authenticate.and_then(scope_from_www_authenticate),
            },
            StatusCode::NOT_FOUND => ApiError::NotFound {
                method,
                url,
                message,
            },
            _ => ApiError::Status {
                method,
                url,
                status,
                message,
            },
        }
    }

    pub fn transport(method: &str, url: &str, err: reqwest::Error) -> Self {
        let chain = error_chain(&err);
        let lower = chain.to_lowercase();
        let innermost = innermost(&err);
        let hint = if lower.contains("certificate") || lower.contains("unknownissuer") {
            "; the server's TLS certificate is not trusted. Set `gled config set tls.ca_file <pem>` (or SSL_CERT_FILE), or as a last resort tls.insecure=true"
        } else if err.is_timeout() {
            "; the request timed out (see api.timeout)"
        } else if lower.contains("dns") || lower.contains("resolve") {
            "; the host name could not be resolved"
        } else if err.is_connect() {
            "; cannot connect (check the URL, network, proxy settings HTTPS_PROXY/NO_PROXY)"
        } else {
            ""
        };
        ApiError::Transport {
            method: method.to_string(),
            url: url.to_string(),
            message: innermost,
            hint: hint.to_string(),
            cause: err,
        }
    }
}

fn scopes_hint(scopes: &Option<String>) -> String {
    match scopes {
        Some(s) => format!(" (required scope: {s})"),
        None => String::new(),
    }
}

/// `Bearer realm="...", error="insufficient_scope", scope="api"` -> `api`.
fn scope_from_www_authenticate(h: &str) -> Option<String> {
    let idx = h.find("scope=\"")?;
    let rest = &h[idx + 7..];
    rest.find('"').map(|end| rest[..end].to_string())
}

/// The deepest cause's message (the useful part of hyper/reqwest error chains).
fn innermost(err: &dyn std::error::Error) -> String {
    let mut cur: &dyn std::error::Error = err;
    while let Some(next) = cur.source() {
        cur = next;
    }
    cur.to_string()
}

fn error_chain(err: &dyn std::error::Error) -> String {
    let mut parts = vec![err.to_string()];
    let mut cur = err.source();
    while let Some(e) = cur {
        let s = e.to_string();
        if !parts.iter().any(|p| p.contains(&s)) {
            parts.push(s);
        }
        cur = e.source();
    }
    parts.join(": ")
}

/// Extract a readable message from GitLab's error body shapes:
/// `{"message": "..."}`, `{"message": {"field": ["is invalid"]}}`, `{"error": "...",
/// "error_description": "..."}`, `{"message": ["..."]}`.
pub fn error_message(body: &Value) -> Option<String> {
    fn flatten(v: &Value) -> Option<String> {
        match v {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => {
                let parts: Vec<_> = a.iter().filter_map(flatten).collect();
                (!parts.is_empty()).then(|| parts.join(", "))
            }
            Value::Object(o) => {
                let parts: Vec<_> = o
                    .iter()
                    .filter_map(|(k, v)| flatten(v).map(|m| format!("{k} {m}")))
                    .collect();
                (!parts.is_empty()).then(|| parts.join("; "))
            }
            Value::Null => None,
            other => Some(other.to_string()),
        }
    }
    if let Some(m) = body.get("message").and_then(flatten) {
        return Some(m);
    }
    match (
        body.get("error").and_then(Value::as_str),
        body.get("error_description").and_then(Value::as_str),
    ) {
        (Some(e), Some(d)) => Some(format!("{e}: {d}")),
        (Some(e), None) => Some(e.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn message_shapes() {
        assert_eq!(
            error_message(&json!({"message": "404 Project Not Found"})).unwrap(),
            "404 Project Not Found"
        );
        assert_eq!(
            error_message(&json!({"message": {"title": ["can't be blank"], "labels": ["bad"]}}))
                .unwrap(),
            "title can't be blank; labels bad"
        );
        assert_eq!(
            error_message(
                &json!({"error": "insufficient_scope", "error_description": "needs api"})
            )
            .unwrap(),
            "insufficient_scope: needs api"
        );
        assert_eq!(error_message(&json!({"other": 1})), None);
    }

    #[test]
    fn forbidden_scope_hint() {
        let e = ApiError::from_response(
            "PUT",
            "https://gl/api/v4/x",
            StatusCode::FORBIDDEN,
            &json!({"error": "insufficient_scope"}),
            Some(r#"Bearer realm="GitLab", error="insufficient_scope", scope="api""#),
        );
        assert!(e.to_string().contains("required scope: api"), "{e}");
    }
}
