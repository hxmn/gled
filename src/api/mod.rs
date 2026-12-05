//! Thin GitLab REST v4 client (ADR-0005, ADR-0014).
//!
//! Every endpoint function lives in [`endpoints`] and links the docs.gitlab.com page it
//! implements. Responses are kept as raw JSON ([`ApiResponse::body`]) and deserialized into
//! lenient models where gled needs typed access.

pub mod endpoints;
pub mod error;
pub mod models;
pub mod pagination;
pub mod retry;
pub mod version;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use reqwest::header::{self, HeaderMap, HeaderValue};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::Semaphore;
use url::Url;

pub use error::ApiError;
pub use pagination::Pager;
use retry::RetryPolicy;

use crate::secret::Secret;

pub type Result<T, E = ApiError> = std::result::Result<T, E>;

/// Percent-encode a path parameter (`group/project` -> `group%2Fproject`).
pub fn enc(s: &str) -> String {
    const SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(s, SET).to_string()
}

/// Settings for [`Client::new`].
#[derive(Debug, Clone)]
pub struct ClientOptions {
    /// GitLab web URL, e.g. `https://gitlab.example.com` or `https://host/gitlab`.
    pub base_url: String,
    pub token: Secret,
    pub concurrency: usize,
    pub timeout: Duration,
    pub ca_file: Option<PathBuf>,
    pub insecure: bool,
    pub retry: RetryPolicy,
}

impl ClientOptions {
    pub fn new(base_url: impl Into<String>, token: Secret) -> Self {
        Self {
            base_url: base_url.into(),
            token,
            concurrency: 8,
            timeout: Duration::from_secs(30),
            ca_file: None,
            insecure: false,
            retry: RetryPolicy::default(),
        }
    }
}

/// Normalize a user-entered GitLab URL: add `https://` if no scheme, drop trailing `/` and a
/// trailing `/api/v4`.
pub fn normalize_base_url(input: &str) -> Result<Url> {
    let trimmed = input.trim();
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let mut url = Url::parse(&with_scheme).map_err(|e| ApiError::BadUrl {
        url: input.to_string(),
        message: e.to_string(),
    })?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(ApiError::BadUrl {
            url: input.to_string(),
            message: "expected an http(s) URL with a host".into(),
        });
    }
    let path = url.path().trim_end_matches('/').to_string();
    let path = path.strip_suffix("/api/v4").unwrap_or(&path).to_string();
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// `host[:port]` of a base URL; the key under which credentials are stored.
pub fn host_key(base: &Url) -> String {
    match (base.host_str(), base.port()) {
        (Some(h), Some(p)) => format!("{h}:{p}"),
        (Some(h), None) => h.to_string(),
        _ => String::new(),
    }
}

/// A request to send. `path` is relative to `<base>/api/v4/` (e.g. `projects/42/issues`).
#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    target: Target,
    query: Vec<(String, String)>,
    body: Option<Value>,
}

#[derive(Debug, Clone)]
enum Target {
    Path(String),
    Url(Url),
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Self {
            method,
            target: Target::Path(path.into()),
            query: Vec::new(),
            body: None,
        }
    }
    pub fn get(path: impl Into<String>) -> Self {
        Self::new(Method::GET, path)
    }
    pub fn post(path: impl Into<String>) -> Self {
        Self::new(Method::POST, path)
    }
    pub fn put(path: impl Into<String>) -> Self {
        Self::new(Method::PUT, path)
    }
    pub fn delete(path: impl Into<String>) -> Self {
        Self::new(Method::DELETE, path)
    }
    pub(crate) fn absolute(method: Method, url: Url) -> Self {
        Self {
            method,
            target: Target::Url(url),
            query: Vec::new(),
            body: None,
        }
    }

    /// Add a query parameter (replacing an existing one with the same key).
    pub fn query(mut self, key: &str, value: impl ToString) -> Self {
        self.set_query(key, value.to_string());
        self
    }

    pub(crate) fn set_query(&mut self, key: &str, value: String) {
        self.query.retain(|(k, _)| k != key);
        self.query.push((key.to_string(), value));
    }

    pub(crate) fn has_query(&self, key: &str) -> bool {
        self.query.iter().any(|(k, _)| k == key)
            || matches!(&self.target, Target::Url(u) if u.query_pairs().any(|(k, _)| k == key))
    }

    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }
}

/// A successful response.
#[derive(Debug, Clone)]
pub struct ApiResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    /// JSON body (`Null` for empty bodies).
    pub body: Value,
    pub url: Url,
}

impl ApiResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    pub fn into_json<T: DeserializeOwned>(self, method: &Method) -> Result<T> {
        serde_json::from_value(self.body).map_err(|e| ApiError::Decode {
            method: method.to_string(),
            url: self.url.to_string(),
            message: e.to_string(),
        })
    }
}

/// The last `RateLimit-*` values GitLab reported.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct RateLimitInfo {
    pub limit: u64,
    pub remaining: u64,
    pub observed: u64,
}

struct Inner {
    requests: AtomicU64,
    rate_limit: std::sync::Mutex<Option<RateLimitInfo>>,
    /// Adaptive throttling: no request starts before this instant (shared by clones).
    not_before: std::sync::Mutex<Option<Instant>>,
    http: reqwest::Client,
    base: Url,
    api: Url,
    sem: Semaphore,
    retry: RetryPolicy,
}

/// Cheap to clone; clones share the connection pool and the concurrency limit.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl Client {
    pub fn new(opts: ClientOptions) -> Result<Self> {
        let base = normalize_base_url(&opts.base_url)?;
        let api = Url::parse(&format!("{}/api/v4/", base.as_str().trim_end_matches('/'))).map_err(
            |e| ApiError::BadUrl {
                url: opts.base_url.clone(),
                message: e.to_string(),
            },
        )?;

        let mut headers = HeaderMap::new();
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", opts.token.expose().trim()))
            .map_err(|_| ApiError::BadUrl {
                url: opts.base_url.clone(),
                message: "the token contains characters that cannot be sent in a header".into(),
            })?;
        auth.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, auth);
        headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));

        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("gled/", env!("CARGO_PKG_VERSION")))
            .default_headers(headers)
            .timeout(opts.timeout)
            .connect_timeout(Duration::from_secs(15));
        if let Some(path) = &opts.ca_file {
            let pem = std::fs::read(path).map_err(|e| ApiError::CaFile {
                path: path.display().to_string(),
                message: e.to_string(),
            })?;
            let certs =
                reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| ApiError::CaFile {
                    path: path.display().to_string(),
                    message: e.to_string(),
                })?;
            builder = builder.tls_certs_merge(certs);
        }
        if opts.insecure {
            tracing::warn!("TLS certificate verification is DISABLED (tls.insecure=true)");
            builder = builder.tls_danger_accept_invalid_certs(true);
        }
        let http = builder.build().map_err(|e| ApiError::BadUrl {
            url: opts.base_url.clone(),
            message: format!("cannot build HTTP client: {e}"),
        })?;
        Ok(Self {
            inner: Arc::new(Inner {
                requests: AtomicU64::new(0),
                rate_limit: std::sync::Mutex::new(None),
                not_before: std::sync::Mutex::new(None),
                http,
                base,
                api,
                sem: Semaphore::new(opts.concurrency.max(1)),
                retry: opts.retry,
            }),
        })
    }

    /// The last rate-limit headers seen, if GitLab sends them.
    pub fn rate_limit(&self) -> Option<RateLimitInfo> {
        self.inner.rate_limit.lock().ok().and_then(|r| *r)
    }

    /// HTTP requests sent so far by this client and its clones (retries included).
    pub fn request_count(&self) -> u64 {
        self.inner.requests.load(Ordering::Relaxed)
    }

    /// The normalized GitLab web URL.
    pub fn base_url(&self) -> &Url {
        &self.inner.base
    }

    fn url_for(&self, req: &Request) -> Result<Url> {
        let mut url = match &req.target {
            Target::Path(p) => self
                .inner
                .api
                .join(p.trim_start_matches('/'))
                .map_err(|e| ApiError::BadUrl {
                    url: p.clone(),
                    message: e.to_string(),
                })?,
            Target::Url(u) => {
                // Never send the token to another origin (e.g. a forged Link header).
                if u.origin() != self.inner.api.origin() {
                    return Err(ApiError::BadUrl {
                        url: u.to_string(),
                        message: "refusing to follow a URL on a different host".into(),
                    });
                }
                u.clone()
            }
        };
        if !req.query.is_empty() {
            let mut pairs = url.query_pairs_mut();
            for (k, v) in &req.query {
                pairs.append_pair(k, v);
            }
        }
        Ok(url)
    }

    /// Slow down when GitLab reports a nearly exhausted rate-limit budget: under 10% left, wait
    /// `(reset - now) / remaining` (max 10 s) before the next request; at 0, wait for the reset
    /// (max 60 s).
    fn note_rate_limit(&self, headers: &HeaderMap) {
        let get = |k: &str| -> Option<u64> { headers.get(k)?.to_str().ok()?.trim().parse().ok() };
        let (Some(remaining), Some(limit)) = (get("ratelimit-remaining"), get("ratelimit-limit"))
        else {
            return;
        };
        if let Ok(mut rl) = self.inner.rate_limit.lock() {
            *rl = Some(RateLimitInfo {
                limit,
                remaining,
                observed: get("ratelimit-observed").unwrap_or(limit.saturating_sub(remaining)),
            });
        }
        if limit == 0 || remaining.saturating_mul(10) >= limit {
            return;
        }
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let until_reset = get("ratelimit-reset")
            .map(|r| r.saturating_sub(now))
            .unwrap_or(60);
        let wait = if remaining == 0 {
            Duration::from_secs(until_reset.clamp(1, 60))
        } else {
            Duration::from_secs_f64((until_reset as f64 / remaining as f64).min(10.0))
        };
        tracing::info!(
            "rate limit nearly exhausted ({remaining}/{limit} left); pausing {:.1}s",
            wait.as_secs_f32()
        );
        let until = Instant::now() + wait;
        let mut nb = self.inner.not_before.lock().expect("throttle lock");
        if nb.is_none_or(|t| t < until) {
            *nb = Some(until);
        }
    }

    async fn throttle(&self) {
        let until = *self.inner.not_before.lock().expect("throttle lock");
        if let Some(t) = until {
            let now = Instant::now();
            if t > now {
                tracing::debug!(
                    "rate limit: waiting {} ms before the next request",
                    (t - now).as_millis()
                );
                tokio::time::sleep(t - now).await;
            }
        }
    }

    /// A request slot; waits longer than 100 ms are logged (they mean the slots are busy).
    async fn permit(&self, method: &Method, url: &Url) -> tokio::sync::SemaphorePermit<'_> {
        let asked = Instant::now();
        let permit = self
            .inner
            .sem
            .acquire()
            .await
            .expect("semaphore is never closed");
        let waited = asked.elapsed();
        if waited > Duration::from_millis(100) {
            tracing::debug!(
                "{method} {url}: waited {} ms for a request slot",
                waited.as_millis()
            );
        }
        permit
    }

    /// Send a request with retries; returns the response or a typed error.
    pub async fn send(&self, req: &Request) -> Result<ApiResponse> {
        let url = self.url_for(req)?;
        let method = req.method.clone();
        let policy = &self.inner.retry;
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.throttle().await;
            let outcome = {
                let _permit = self.permit(&method, &url).await;
                let started = Instant::now();
                self.inner.requests.fetch_add(1, Ordering::Relaxed);
                let mut rb = self.inner.http.request(method.clone(), url.clone());
                if let Some(body) = &req.body {
                    rb = rb.json(body);
                }
                let res = rb.send().await;
                match res {
                    Ok(resp) => {
                        let status = resp.status();
                        let headers = resp.headers().clone();
                        self.note_rate_limit(&headers);
                        let final_url = resp.url().clone();
                        let bytes = resp
                            .bytes()
                            .await
                            .map_err(|e| ApiError::transport(method.as_str(), url.as_str(), e));
                        tracing::debug!(
                            "{method} {} -> {} ({} ms)",
                            url,
                            status.as_u16(),
                            started.elapsed().as_millis()
                        );
                        bytes.map(|b| Ok((status, headers, final_url, b)))
                    }
                    Err(e) => {
                        tracing::debug!(
                            "{method} {} -> {e} ({} ms)",
                            url,
                            started.elapsed().as_millis()
                        );
                        Ok(Err(e))
                    }
                }
            };

            match outcome? {
                Ok((status, headers, final_url, bytes)) => {
                    if status.is_success() {
                        let body = parse_body(&bytes).map_err(|message| ApiError::Decode {
                            method: method.to_string(),
                            url: url.to_string(),
                            message,
                        })?;
                        return Ok(ApiResponse {
                            status,
                            headers,
                            body,
                            url: final_url,
                        });
                    }
                    if attempt < policy.max_attempts && policy.retry_status(&method, status) {
                        let delay = policy.delay(attempt, Some(&headers), SystemTime::now());
                        tracing::info!(
                            "{method} {url}: {} — retrying in {:.1}s (attempt {attempt}/{})",
                            status.as_u16(),
                            delay.as_secs_f32(),
                            policy.max_attempts
                        );
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    if status == StatusCode::TOO_MANY_REQUESTS {
                        return Err(ApiError::RateLimited {
                            method: method.to_string(),
                            url: url.to_string(),
                            attempts: attempt,
                        });
                    }
                    if String::from_utf8_lossy(&bytes)
                        .trim_start()
                        .starts_with('<')
                    {
                        // The GitLab API always answers JSON; HTML means a proxy, a login page
                        // or a non-GitLab server.
                        return Err(ApiError::Decode {
                            method: method.to_string(),
                            url: url.to_string(),
                            message: format!(
                                "HTTP {} with an HTML page instead of the GitLab API; is {} the root URL of a GitLab instance?",
                                status.as_u16(),
                                self.inner.base.as_str().trim_end_matches('/')
                            ),
                        });
                    }
                    let body = parse_body(&bytes).unwrap_or_else(|_| {
                        Value::String(
                            String::from_utf8_lossy(&bytes)
                                .trim()
                                .chars()
                                .take(200)
                                .collect(),
                        )
                    });
                    let body = if let Value::String(s) = &body {
                        serde_json::json!({ "message": s })
                    } else {
                        body
                    };
                    let www = headers
                        .get(header::WWW_AUTHENTICATE)
                        .and_then(|v| v.to_str().ok());
                    return Err(ApiError::from_response(
                        method.as_str(),
                        url.as_str(),
                        status,
                        &body,
                        www,
                    ));
                }
                Err(e) => {
                    if attempt < policy.max_attempts && policy.retry_transport(&method, &e) {
                        let delay = policy.delay(attempt, None, SystemTime::now());
                        tracing::info!(
                            "{method} {url}: {e} — retrying in {:.1}s (attempt {attempt}/{})",
                            delay.as_secs_f32(),
                            policy.max_attempts
                        );
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    return Err(ApiError::transport(method.as_str(), url.as_str(), e));
                }
            }
        }
    }

    /// Stream a GET response body into `dest` (created with parent dirs). Fails without writing
    /// anything if the server reports a size above `max_bytes`; returns the bytes written.
    pub async fn download(
        &self,
        req: &Request,
        dest: &std::path::Path,
        max_bytes: u64,
    ) -> Result<u64> {
        let url = self.url_for(req)?;
        let method = req.method.clone();
        let err = |e| ApiError::transport(method.as_str(), url.as_str(), e);
        let io = |e: std::io::Error| ApiError::Decode {
            method: "GET".into(),
            url: url.to_string(),
            message: format!("cannot write {}: {e}", dest.display()),
        };
        let _permit = self
            .inner
            .sem
            .acquire()
            .await
            .expect("semaphore is never closed");
        self.inner.requests.fetch_add(1, Ordering::Relaxed);
        let mut resp = self
            .inner
            .http
            .get(url.clone())
            .timeout(Duration::from_secs(600))
            .send()
            .await
            .map_err(err)?;
        let status = resp.status();
        if !status.is_success() {
            return Err(ApiError::from_response(
                "GET",
                url.as_str(),
                status,
                &Value::Null,
                None,
            ));
        }
        if resp.content_length().is_some_and(|n| n > max_bytes) {
            return Err(ApiError::Decode {
                method: "GET".into(),
                url: url.to_string(),
                message: format!("larger than the {max_bytes} byte limit"),
            });
        }
        if let Some(dir) = dest.parent() {
            tokio::fs::create_dir_all(dir).await.map_err(io)?;
        }
        let tmp = dest.with_extension("part");
        let mut file = tokio::fs::File::create(&tmp).await.map_err(io)?;
        let mut written = 0u64;
        while let Some(chunk) = resp.chunk().await.map_err(err)? {
            written += chunk.len() as u64;
            if written > max_bytes {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(ApiError::Decode {
                    method: "GET".into(),
                    url: url.to_string(),
                    message: format!("larger than the {max_bytes} byte limit"),
                });
            }
            tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
                .await
                .map_err(io)?;
        }
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(io)?;
        drop(file);
        tokio::fs::rename(&tmp, dest).await.map_err(io)?;
        Ok(written)
    }

    /// GET a plain-text body (e.g. a job log); invalid UTF-8 is replaced.
    pub async fn get_text(&self, req: &Request) -> Result<String> {
        let url = self.url_for(req)?;
        let _permit = self.permit(&Method::GET, &url).await;
        self.inner.requests.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let fail = |e: reqwest::Error| {
            tracing::debug!("GET {url} -> {e} ({} ms)", started.elapsed().as_millis());
            ApiError::transport("GET", url.as_str(), e)
        };
        let resp = self
            .inner
            .http
            .get(url.clone())
            .header(header::ACCEPT, "text/plain, */*")
            .send()
            .await
            .map_err(fail)?;
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(fail)?;
        tracing::debug!(
            "GET {url} -> {} ({} ms, {} bytes)",
            status.as_u16(),
            started.elapsed().as_millis(),
            bytes.len()
        );
        if !status.is_success() {
            let body = parse_body(&bytes).unwrap_or(Value::Null);
            return Err(ApiError::from_response(
                "GET",
                url.as_str(),
                status,
                &body,
                None,
            ));
        }
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// GET and deserialize.
    pub async fn get_json<T: DeserializeOwned>(&self, req: Request) -> Result<T> {
        let method = req.method.clone();
        self.send(&req).await?.into_json(&method)
    }

    /// Iterate over a paginated list endpoint.
    pub fn pager(&self, req: Request) -> Pager {
        Pager::new(self.clone(), req)
    }
}

fn parse_body(bytes: &[u8]) -> std::result::Result<Value, String> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(Value::Null);
    }
    serde_json::from_slice(bytes).map_err(|e| {
        let preview: String = String::from_utf8_lossy(bytes).chars().take(120).collect();
        format!("not JSON ({e}): {preview:?}; is the URL a GitLab instance?")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_paths() {
        assert_eq!(enc("acme/back end/api"), "acme%2Fback%20end%2Fapi");
        assert_eq!(enc("a-b_c.d~e"), "a-b_c.d~e");
    }

    #[test]
    fn normalizes_urls() {
        let n = |s: &str| normalize_base_url(s).unwrap().to_string();
        assert_eq!(n("gitlab.example.com"), "https://gitlab.example.com/");
        assert_eq!(n("https://gl.example.com/"), "https://gl.example.com/");
        assert_eq!(n("https://host/gitlab/api/v4/"), "https://host/gitlab");
        assert_eq!(n("http://localhost:8929"), "http://localhost:8929/");
        assert!(normalize_base_url("ftp://x").is_err());
        assert_eq!(
            host_key(&normalize_base_url("http://localhost:8929").unwrap()),
            "localhost:8929"
        );
        assert_eq!(
            host_key(&normalize_base_url("https://gl.example.com:443").unwrap()),
            "gl.example.com"
        );
    }

    #[test]
    fn builds_urls_relative_to_api_root() {
        let c = Client::new(ClientOptions::new("https://host/gitlab", Secret::new("t"))).unwrap();
        let u = c
            .url_for(&Request::get(format!("projects/{}", enc("a/b"))).query("x", "1 2"))
            .unwrap();
        assert_eq!(
            u.as_str(),
            "https://host/gitlab/api/v4/projects/a%2Fb?x=1+2"
        );
        let foreign = Request::absolute(Method::GET, Url::parse("https://evil/x").unwrap());
        assert!(c.url_for(&foreign).is_err());
    }
}
