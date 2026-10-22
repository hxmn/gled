//! Opt-in WebSocket wake-ups (`--websocket`, ADR-0016): GraphQL subscriptions over ActionCable
//! (`/-/cable`). A message only makes the engine poll right away; the data always comes from
//! REST. The API is undocumented, so any failure falls back to plain polling (reconnecting with
//! backoff) without bothering the user.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_rustls::rustls;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use super::engine::Command;
use crate::secret::Secret;

/// Subscriptions per connection: two per project.
const MAX_PROJECTS: usize = 25;
/// At most one wake-up per this period.
const DEBOUNCE: Duration = Duration::from_secs(2);
/// GitLab pings every 3 s; silence this long means the connection is dead.
const IDLE: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub struct Config {
    pub base: url::Url,
    pub token: Secret,
    pub project_ids: Vec<u64>,
    pub ca_file: Option<PathBuf>,
    pub insecure: bool,
}

/// Keep a subscription connection up until `wake` closes. `connected` mirrors its state.
pub async fn run(cfg: Config, wake: mpsc::Sender<Command>, connected: Arc<AtomicBool>) {
    let mut backoff = Duration::from_secs(5);
    loop {
        let started = Instant::now();
        let result = session(&cfg, &wake, &connected).await;
        connected.store(false, Ordering::Relaxed);
        if wake.is_closed() {
            return;
        }
        if let Err(e) = result {
            tracing::debug!("websocket: {e}");
        }
        if started.elapsed() > Duration::from_secs(60) {
            backoff = Duration::from_secs(5);
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(300));
    }
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// The `/-/cable` URL for a GitLab base URL (relative URL roots kept).
pub fn cable_url(base: &url::Url) -> Result<url::Url, String> {
    let mut u = base.clone();
    let scheme = if base.scheme() == "https" {
        "wss"
    } else {
        "ws"
    };
    u.set_scheme(scheme)
        .map_err(|()| "bad scheme".to_string())?;
    let path = format!("{}/-/cable", base.path().trim_end_matches('/'));
    u.set_path(&path);
    Ok(u)
}

/// ActionCable `subscribe` commands: pipeline and job status updates per project.
pub fn subscriptions(project_ids: &[u64]) -> Vec<String> {
    let mut out = Vec::new();
    for (n, pid) in project_ids.iter().take(MAX_PROJECTS).enumerate() {
        let gid = format!("gid://gitlab/Project/{pid}");
        for (op, query) in [
            (
                "gledPipelines",
                "subscription gledPipelines($projectId: ProjectID!) { ciPipelineStatusesUpdated(projectId: $projectId) { id status } }",
            ),
            (
                "gledJobs",
                "subscription gledJobs($projectId: ProjectID!) { ciJobProcessed(projectId: $projectId) { id status } }",
            ),
        ] {
            let identifier = json!({
                "channel": "GraphqlChannel",
                "query": query,
                "variables": {"projectId": gid},
                "operationName": op,
                "nonce": format!("gled-{n}-{op}"),
            });
            out.push(
                json!({"command": "subscribe", "identifier": identifier.to_string()}).to_string(),
            );
        }
    }
    out
}

/// What an ActionCable frame means for us.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    Welcome,
    Ping,
    Confirmed,
    Rejected,
    Disconnect(String),
    /// A subscription result with data: something changed.
    Update,
    Other,
}

pub fn classify(text: &str) -> Frame {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return Frame::Other;
    };
    match v.get("type").and_then(Value::as_str) {
        Some("welcome") => return Frame::Welcome,
        Some("ping") => return Frame::Ping,
        Some("confirm_subscription") => return Frame::Confirmed,
        Some("reject_subscription") => return Frame::Rejected,
        Some("disconnect") => {
            let reason = v.get("reason").and_then(Value::as_str).unwrap_or("");
            return Frame::Disconnect(reason.to_string());
        }
        _ => {}
    }
    let data = v.pointer("/message/result/data");
    let changed = data
        .and_then(Value::as_object)
        .is_some_and(|d| d.values().any(|x| !x.is_null()));
    if changed { Frame::Update } else { Frame::Other }
}

fn tls_config(cfg: &Config) -> Result<rustls::ClientConfig, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    if cfg.insecure {
        return Ok(builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
            .with_no_client_auth());
    }
    let extra = match &cfg.ca_file {
        Some(path) => {
            use rustls::pki_types::CertificateDer;
            use rustls::pki_types::pem::PemObject;
            let pem = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            CertificateDer::pem_slice_iter(&pem)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("{}: {e}", path.display()))?
        }
        None => Vec::new(),
    };
    let verifier = rustls_platform_verifier::Verifier::new_with_extra_roots(extra, provider)
        .map_err(|e| e.to_string())?;
    Ok(builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth())
}

async fn connect(cfg: &Config) -> Result<Box<dyn Io>, String> {
    let host = cfg.base.host_str().ok_or("no host")?.to_string();
    let port = cfg.base.port_or_known_default().ok_or("no port")?;
    let tcp = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::net::TcpStream::connect((host.as_str(), port)),
    )
    .await
    .map_err(|_| "connect timeout".to_string())?
    .map_err(|e| e.to_string())?;
    if cfg.base.scheme() != "https" {
        return Ok(Box::new(tcp));
    }
    let connector = tokio_rustls::TlsConnector::from(Arc::new(tls_config(cfg)?));
    let name = rustls::pki_types::ServerName::try_from(host).map_err(|e| e.to_string())?;
    let tls = connector
        .connect(name, tcp)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Box::new(tls))
}

async fn session(
    cfg: &Config,
    wake: &mpsc::Sender<Command>,
    connected: &AtomicBool,
) -> Result<(), String> {
    let url = cable_url(&cfg.base)?;
    let mut req = url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    let headers = req.headers_mut();
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", cfg.token.expose()))
        .map_err(|_| "token is not a valid header".to_string())?;
    auth.set_sensitive(true);
    headers.insert("authorization", auth);
    let origin = cfg.base.origin().ascii_serialization();
    if let Ok(o) = HeaderValue::from_str(&origin) {
        headers.insert("origin", o);
    }
    headers.insert(
        "user-agent",
        HeaderValue::from_static(concat!("gled/", env!("CARGO_PKG_VERSION"))),
    );
    let stream = connect(cfg).await?;
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::client_async(req, stream),
    )
    .await
    .map_err(|_| "handshake timeout".to_string())?
    .map_err(|e| e.to_string())?;

    let mut last_wake: Option<Instant> = None;
    let mut subscribed = false;
    loop {
        let msg = match tokio::time::timeout(IDLE, ws.next()).await {
            Err(_) => return Err("no ping for 30 s".into()),
            Ok(None) => return Err("closed".into()),
            Ok(Some(Err(e))) => return Err(e.to_string()),
            Ok(Some(Ok(m))) => m,
        };
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Ping(p) => {
                ws.send(Message::Pong(p)).await.map_err(|e| e.to_string())?;
                continue;
            }
            Message::Close(_) => return Err("closed by GitLab".into()),
            _ => continue,
        };
        match classify(&text) {
            Frame::Welcome if !subscribed => {
                for s in subscriptions(&cfg.project_ids) {
                    ws.send(Message::text(s)).await.map_err(|e| e.to_string())?;
                }
                subscribed = true;
            }
            Frame::Confirmed => connected.store(true, Ordering::Relaxed),
            Frame::Rejected => tracing::debug!("websocket: a subscription was rejected"),
            Frame::Disconnect(reason) => return Err(format!("disconnected: {reason}")),
            Frame::Update if last_wake.is_none_or(|t| t.elapsed() >= DEBOUNCE) => {
                last_wake = Some(Instant::now());
                if wake.send(Command::Wake).await.is_err() {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
}

/// `tls.insecure`: accept any certificate (the REST client warns about it already).
#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cable_urls() {
        let u = |s: &str| cable_url(&url::Url::parse(s).unwrap()).unwrap().to_string();
        assert_eq!(
            u("https://gitlab.example.com"),
            "wss://gitlab.example.com/-/cable"
        );
        assert_eq!(u("http://localhost:8929/"), "ws://localhost:8929/-/cable");
        assert_eq!(u("https://host/gitlab"), "wss://host/gitlab/-/cable");
    }

    #[test]
    fn subscribe_commands() {
        let subs = subscriptions(&[1, 2]);
        assert_eq!(subs.len(), 4);
        let v: Value = serde_json::from_str(&subs[0]).unwrap();
        assert_eq!(v["command"], "subscribe");
        let id: Value = serde_json::from_str(v["identifier"].as_str().unwrap()).unwrap();
        assert_eq!(id["channel"], "GraphqlChannel");
        assert_eq!(id["variables"]["projectId"], "gid://gitlab/Project/1");
        assert!(
            id["query"]
                .as_str()
                .unwrap()
                .contains("ciPipelineStatusesUpdated")
        );
        assert_eq!(
            subscriptions(&(0..100).collect::<Vec<_>>()).len(),
            2 * MAX_PROJECTS
        );
    }

    #[test]
    fn frames() {
        assert_eq!(classify(r#"{"type":"welcome"}"#), Frame::Welcome);
        assert_eq!(classify(r#"{"type":"ping","message":1}"#), Frame::Ping);
        assert_eq!(
            classify(r#"{"identifier":"x","type":"confirm_subscription"}"#),
            Frame::Confirmed
        );
        assert_eq!(
            classify(r#"{"type":"disconnect","reason":"unauthorized","reconnect":false}"#),
            Frame::Disconnect("unauthorized".into())
        );
        let update = r#"{"identifier":"x","message":{"result":{"data":{"ciPipelineStatusesUpdated":{"id":"gid://gitlab/Ci::Pipeline/9","status":"RUNNING"}}},"more":true}}"#;
        assert_eq!(classify(update), Frame::Update);
        let initial = r#"{"identifier":"x","message":{"result":{"data":{"ciPipelineStatusesUpdated":null}},"more":true}}"#;
        assert_eq!(classify(initial), Frame::Other);
        assert_eq!(classify("not json"), Frame::Other);
    }
}
