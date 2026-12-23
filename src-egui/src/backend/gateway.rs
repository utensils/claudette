//! Claudette's translating gateway for the egui shell: a localhost HTTP
//! server that speaks Anthropic's Messages API to Claude Code and OpenAI's
//! Responses (or Chat Completions) API to the backend's endpoint.
//!
//! Behaviour:
//! - Listeners are keyed on `(backend_id, config/secret/model hash)` so
//!   concurrent sessions using different configs coexist cleanly; `shutdown_all`
//!   stops every listener on app exit.
//! - `127.0.0.1` on an ephemeral port; every route except health checks
//!   requires the per-server token (`Authorization: Bearer` or `x-api-key`),
//!   which Claude Code receives as `ANTHROPIC_AUTH_TOKEN`. Health probes return
//!   immediately after parsing headers without reading a request body.
//! - Routes: `POST /v1/messages`, `POST /v1/messages/count_tokens`,
//!   `GET /v1/models`, `GET|HEAD /health`, `HEAD /`.
//! - The upstream API key goes out as `Authorization: Bearer`; it never
//!   reaches the Claude Code process.
//! - Tool-call arguments are buffered by upstream index and validated as JSON
//!   objects before emission so interleaved parallel calls never collide and
//!   truncated streams surface as explicit API errors.
//!
//! Wire translation lives in [`super::gateway_translate`].

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use claudette::agent_backend::{
    AgentBackendConfig, AgentBackendKind, AgentBackendRuntime, AgentBackendRuntimeHarness,
};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

use super::gateway_translate::{
    GatewayError, SseParser, StreamTranslator, Upstream, message_from_upstream, preflight_context,
    request_model, sse_frame, upstream_request,
};

const DEFAULT_OPENAI_BASE: &str = "https://api.openai.com";
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
const MAX_CONCURRENT_CONNS: usize = 64;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_DEADLINE: Duration = Duration::from_secs(60);
const UPSTREAM_READ_TIMEOUT: Duration = Duration::from_secs(300);

/// What a running server needs to answer a request.
struct Upstreams {
    config: AgentBackendConfig,
    secret: Option<String>,
    token: String,
    client: reqwest::Client,
    /// Set once the endpoint answered 404/405 for `/responses`: every later
    /// call goes straight to Chat Completions.
    chat_only: AtomicBool,
}

struct Server {
    base_url: String,
    token: String,
    runtime_hash: String,
    task: tokio::task::JoinHandle<()>,
}

fn registry() -> &'static Mutex<HashMap<(String, String), Server>> {
    static SERVERS: OnceLock<Mutex<HashMap<(String, String), Server>>> = OnceLock::new();
    SERVERS.get_or_init(Default::default)
}

/// Stop every gateway (app exit).
pub fn shutdown_all() {
    if let Ok(mut servers) = registry().lock() {
        for (_, server) in servers.drain() {
            server.task.abort();
        }
    }
}

/// A random 64-hex bearer token for one server.
fn new_token() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Fingerprint of everything a server was started with.
pub fn server_hash(
    config: &AgentBackendConfig,
    secret: Option<&str>,
    model: Option<&str>,
) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(config)
        .unwrap_or_default()
        .hash(&mut h);
    secret.hash(&mut h);
    model.hash(&mut h);
    format!("gw-{:016x}", h.finish())
}

/// Start (or reuse) the gateway for `config`. Returns `(base_url, token, hash)`.
/// Must run inside the worker's tokio runtime.
pub fn ensure(
    config: &AgentBackendConfig,
    secret: Option<String>,
    model: Option<&str>,
) -> Result<(String, String, String), String> {
    let hash = server_hash(config, secret.as_deref(), model);
    let key = (config.id.clone(), hash.clone());
    let mut servers = registry().lock().map_err(|e| e.to_string())?;
    if let Some(existing) = servers.get(&key)
        && !existing.task.is_finished()
    {
        return Ok((
            existing.base_url.clone(),
            existing.token.clone(),
            existing.runtime_hash.clone(),
        ));
    }
    if let Some(old) = servers.remove(&key) {
        old.task.abort();
    }
    let handle = tokio::runtime::Handle::try_current()
        .map_err(|_| "The translating gateway needs the worker runtime".to_string())?;
    let _guard = handle.enter();
    let std_listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .map_err(|e| format!("Failed to bind backend gateway: {e}"))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("Failed to configure backend gateway: {e}"))?;
    let port = std_listener
        .local_addr()
        .map_err(|e| format!("Failed to read gateway address: {e}"))?
        .port();
    let listener = TcpListener::from_std(std_listener)
        .map_err(|e| format!("Failed to start backend gateway: {e}"))?;
    let token = new_token();
    let mut config = config.clone();
    if let Some(m) = model.map(str::trim).filter(|m| !m.is_empty()) {
        config.default_model = Some(m.to_string());
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(UPSTREAM_READ_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build gateway HTTP client: {e}"))?;
    let up = Arc::new(Upstreams {
        config,
        secret,
        token: token.clone(),
        client,
        chat_only: AtomicBool::new(false),
    });
    let base_url = format!("http://127.0.0.1:{port}");
    // Include bound port in runtime_hash so a restarted gateway never causes
    // persistent sessions to reuse a dead port/token.
    let runtime_hash = format!("{hash}-p{port}");
    tracing::info!(target: "claudette::backend", backend_id = %up.config.id, %base_url, "gateway listening");
    let task = tokio::spawn(serve(listener, up));
    servers.insert(
        key,
        Server {
            base_url: base_url.clone(),
            token: token.clone(),
            runtime_hash: runtime_hash.clone(),
            task,
        },
    );
    Ok((base_url, token, runtime_hash))
}

/// The Claude Code runtime for a gateway backend: Claude Code talks to the
/// local server with its token; the server holds the real API key.
pub fn runtime(
    backend: &AgentBackendConfig,
    model: Option<&str>,
    secret: Option<String>,
) -> Result<AgentBackendRuntime, String> {
    if backend.kind == AgentBackendKind::OpenAiApi && secret.is_none() {
        return Err("OpenAI API backend requires an API key in Settings → Models".to_string());
    }
    let model = model.map(str::trim).filter(|m| !m.is_empty());
    let (base_url, token, hash) = ensure(backend, secret, model)?;
    Ok(AgentBackendRuntime {
        backend_id: Some(backend.id.clone()),
        harness: AgentBackendRuntimeHarness::ClaudeCode,
        env: runtime_env(backend, &base_url, &token, model),
        hash,
        ..Default::default()
    })
}

/// The env Claude Code is launched with for a gateway backend.
pub fn runtime_env(
    backend: &AgentBackendConfig,
    base_url: &str,
    token: &str,
    model: Option<&str>,
) -> Vec<(String, String)> {
    let mut env = vec![
        ("ANTHROPIC_BASE_URL".to_string(), base_url.to_string()),
        ("ANTHROPIC_AUTH_TOKEN".to_string(), token.to_string()),
        (
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".to_string(),
            "1".to_string(),
        ),
    ];
    // `append_custom_model_env`.
    if let Some(model) = model {
        for key in [
            "ANTHROPIC_CUSTOM_MODEL_OPTION",
            "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
        ] {
            env.push((key.to_string(), model.to_string()));
        }
        env.push((
            "ANTHROPIC_CUSTOM_MODEL_OPTION_DESCRIPTION".to_string(),
            format!("{} via Claudette", backend.label),
        ));
        env.push(("CLAUDE_CODE_SUBAGENT_MODEL".to_string(), model.to_string()));
    }
    env
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

async fn serve(listener: TcpListener, up: Arc<Upstreams>) {
    let sem = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_CONNS));
    loop {
        let Ok(permit) = sem.clone().acquire_owned().await else {
            return;
        };
        let Ok((stream, peer)) = listener.accept().await else {
            drop(permit);
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        };
        let up = up.clone();
        crate::backend::spawn_detached(async move {
            let _permit = permit;
            if let Err(err) = handle(stream, &up).await {
                tracing::warn!(target: "claudette::backend", backend_id = %up.config.id, %peer, error = %err, "gateway connection error");
            }
        });
    }
}

/// One parsed HTTP/1.1 request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The path without its query string.
    pub path: String,
    /// Header names lower-cased.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn read_with_timeout<S: AsyncRead + Unpin>(
    stream: &mut S,
    tmp: &mut [u8],
) -> Result<usize, String> {
    tokio::time::timeout(READ_TIMEOUT, stream.read(tmp))
        .await
        .map_err(|_| "request read timed out".to_string())?
        .map_err(|e| format!("read failed: {e}"))
}

enum HeadResult {
    Eof,
    Unauthorized,
    Ready {
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        rest: Vec<u8>,
    },
}

async fn read_head<S: AsyncRead + Unpin>(
    stream: &mut S,
    required_token: Option<&str>,
) -> Result<HeadResult, String> {
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 8192];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err("request headers too large".into());
        }
        let n = read_with_timeout(stream, &mut tmp).await?;
        if n == 0 {
            return if buf.is_empty() {
                Ok(HeadResult::Eof)
            } else {
                Err("connection closed mid-request".into())
            };
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut parts = lines.next().unwrap_or("").split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("");
    let path = target
        .split_once('?')
        .map_or(target, |(p, _)| p)
        .to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    if let Some(token) = required_token {
        let probe = Request {
            method: method.clone(),
            path: path.clone(),
            headers: headers.clone(),
            body: Vec::new(),
        };
        if route_requires_auth(&probe.method, &probe.path) && !auth_matches(&probe, token) {
            return Ok(HeadResult::Unauthorized);
        }
    }
    let rest = buf.split_off(header_end + 4);
    Ok(HeadResult::Ready {
        method,
        path,
        headers,
        rest,
    })
}

async fn read_chunked_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    mut raw: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    let mut tmp = [0_u8; 8192];
    loop {
        let line_end = loop {
            if let Some(rel) = raw[pos..].windows(2).position(|w| w == b"\r\n") {
                break rel;
            }
            if raw.len().saturating_sub(pos) > 4096 {
                return Err("chunk header too large".into());
            }
            let n = read_with_timeout(stream, &mut tmp).await?;
            if n == 0 {
                return Err("connection closed mid-chunk header".into());
            }
            raw.extend_from_slice(&tmp[..n]);
        };
        let size_line = String::from_utf8_lossy(&raw[pos..pos + line_end]).to_string();
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("bad chunk size `{size_hex}`"))?;
        let new_total = out
            .len()
            .checked_add(size)
            .ok_or_else(|| "chunked body size overflow".to_string())?;
        if new_total > MAX_BODY_BYTES {
            return Err("request body too large".into());
        }
        pos = pos
            .checked_add(line_end)
            .and_then(|p| p.checked_add(2))
            .ok_or_else(|| "chunk offset overflow".to_string())?;
        if size == 0 {
            return Ok(out);
        }
        let needed = size
            .checked_add(2)
            .ok_or_else(|| "chunk size overflow".to_string())?;
        while raw.len().saturating_sub(pos) < needed {
            let n = read_with_timeout(stream, &mut tmp).await?;
            if n == 0 {
                return Err("connection closed mid-body".into());
            }
            raw.extend_from_slice(&tmp[..n]);
        }
        let data_end = pos + size;
        if &raw[data_end..data_end + 2] != b"\r\n" {
            return Err("malformed chunk terminator".into());
        }
        out.extend_from_slice(&raw[pos..data_end]);
        pos = data_end + 2;
        // Periodically compact consumed bytes so memory stays O(remaining).
        if pos > 65536 {
            raw.drain(..pos);
            pos = 0;
        }
    }
}

async fn read_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    headers: &[(String, String)],
    mut rest: Vec<u8>,
) -> Result<Vec<u8>, String> {
    let find = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let chunked =
        find("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    if chunked {
        return read_chunked_body(stream, rest).await;
    }
    let len = find("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if len > MAX_BODY_BYTES {
        return Err("request body too large".into());
    }
    let mut tmp = [0_u8; 8192];
    while rest.len() < len {
        let n = read_with_timeout(stream, &mut tmp).await?;
        if n == 0 {
            return Err("connection closed mid-body".into());
        }
        rest.extend_from_slice(&tmp[..n]);
    }
    rest.truncate(len);
    Ok(rest)
}

/// Read one request (`Content-Length` or chunked body). `None`: the peer
/// closed before sending anything.
#[cfg(test)]
pub async fn read_request<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Option<Request>, String> {
    match read_head(stream, None).await? {
        HeadResult::Eof | HeadResult::Unauthorized => Ok(None),
        HeadResult::Ready {
            method,
            path,
            headers,
            rest,
        } => {
            let body = read_body(stream, &headers, rest).await?;
            Ok(Some(Request {
                method,
                path,
                headers,
                body,
            }))
        }
    }
}

/// A complete chunked body, or `None` while more bytes are needed.
#[cfg(test)]
pub fn decode_chunked(raw: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let Some(line_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let size_line = String::from_utf8_lossy(&raw[pos..pos + line_end]).to_string();
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("bad chunk size `{size_hex}`"))?;
        let new_total = out
            .len()
            .checked_add(size)
            .ok_or_else(|| "chunked body size overflow".to_string())?;
        if new_total > MAX_BODY_BYTES {
            return Err("request body too large".into());
        }
        pos = pos
            .checked_add(line_end)
            .and_then(|p| p.checked_add(2))
            .ok_or_else(|| "chunk offset overflow".to_string())?;
        if size == 0 {
            return Ok(Some(out));
        }
        let end = pos
            .checked_add(size)
            .and_then(|e| e.checked_add(2))
            .ok_or_else(|| "chunk bounds overflow".to_string())?;
        if raw.len() < end {
            return Ok(None);
        }
        if &raw[pos + size..end] != b"\r\n" {
            return Err("malformed chunk terminator".into());
        }
        out.extend_from_slice(&raw[pos..pos + size]);
        pos = end;
    }
}

/// Whether a route needs the server token (everything but health checks).
pub fn route_requires_auth(method: &str, path: &str) -> bool {
    !matches!(
        (method, path),
        ("HEAD", "/") | ("HEAD", "/health") | ("GET", "/health")
    )
}

/// `Authorization: Bearer <token>` or `x-api-key: <token>`.
pub fn auth_matches(req: &Request, token: &str) -> bool {
    let bearer = req.header("authorization").is_some_and(|v| {
        let mut parts = v.split_whitespace();
        parts
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
            && parts.next().is_some_and(|t| ct_eq(t, token))
            && parts.next().is_none()
    });
    bearer || req.header("x-api-key").is_some_and(|t| ct_eq(t, token))
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        502 => "Bad Gateway",
        _ => "Error",
    }
}

async fn write_json<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    value: &Value,
) -> Result<(), String> {
    let body = value.to_string();
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    stream
        .write_all(body.as_bytes())
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    let _ = stream.shutdown().await;
    Ok(())
}

async fn write_chunk<S: AsyncWrite + Unpin>(stream: &mut S, data: &str) -> Result<(), String> {
    if data.is_empty() {
        return Ok(());
    }
    let framed = format!("{:x}\r\n{data}\r\n", data.len());
    stream
        .write_all(framed.as_bytes())
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("flush failed: {e}"))
}

fn not_found() -> Value {
    json!({"type": "error", "error": {"type": "not_found_error", "message": "Not found"}})
}

async fn handle(mut stream: tokio::net::TcpStream, up: &Upstreams) -> Result<(), String> {
    enum ReadOutcome {
        Eof,
        Unauthorized,
        HealthHead,
        HealthGet,
        Request(Request),
    }
    // Bound the entire request-read phase (headers + body) with an absolute
    // deadline in addition to per-read timeouts so slow-drip clients cannot
    // pin semaphore slots indefinitely.
    let outcome = tokio::time::timeout(REQUEST_DEADLINE, async {
        let (method, path, headers, rest) = match read_head(&mut stream, Some(&up.token)).await? {
            HeadResult::Eof => return Ok(ReadOutcome::Eof),
            HeadResult::Unauthorized => return Ok(ReadOutcome::Unauthorized),
            HeadResult::Ready {
                method,
                path,
                headers,
                rest,
            } => (method, path, headers, rest),
        };
        // Answer unauthenticated health probes immediately after headers
        // without calling `read_body()` so probes can never allocate buffers.
        match (method.as_str(), path.as_str()) {
            ("HEAD", "/" | "/health") => return Ok(ReadOutcome::HealthHead),
            ("GET", "/health") => return Ok(ReadOutcome::HealthGet),
            _ => {}
        }
        let body = read_body(&mut stream, &headers, rest).await?;
        Ok::<_, String>(ReadOutcome::Request(Request {
            method,
            path,
            headers,
            body,
        }))
    })
    .await
    .map_err(|_| "request deadline exceeded".to_string())??;

    let req = match outcome {
        ReadOutcome::Eof => return Ok(()),
        ReadOutcome::Unauthorized => {
            return write_json(
                &mut stream,
                401,
                &json!({"type": "error", "error": {"type": "authentication_error", "message": "Unauthorized"}}),
            )
            .await;
        }
        ReadOutcome::HealthHead => {
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .map_err(|e| format!("write failed: {e}"))?;
            let _ = stream.shutdown().await;
            return Ok(());
        }
        ReadOutcome::HealthGet => {
            return write_json(&mut stream, 200, &json!({"ok": true})).await;
        }
        ReadOutcome::Request(req) => req,
    };
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/v1/models") => write_json(&mut stream, 200, &models_body(&up.config)).await,
        ("POST", "/v1/messages/count_tokens") => {
            let approx = req.body.len() / 4;
            write_json(&mut stream, 200, &json!({"input_tokens": approx})).await
        }
        ("POST", "/v1/messages") => {
            let body = match serde_json::from_slice::<Value>(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    let err = GatewayError {
                        status: 400,
                        message: format!("invalid messages request: {e}"),
                    };
                    return write_json(&mut stream, 400, &err.envelope()).await;
                }
            };
            messages(&mut stream, up, body).await
        }
        _ => write_json(&mut stream, 404, &not_found()).await,
    }
}

/// `GET /v1/models`: the card's models in Anthropic's list shape.
pub fn models_body(config: &AgentBackendConfig) -> Value {
    let data: Vec<Value> = config
        .manual_models
        .iter()
        .chain(&config.discovered_models)
        .map(|m| json!({"id": m.id, "display_name": m.label, "type": "model"}))
        .collect();
    json!({"data": data, "has_more": false})
}

/// The upstream URL for `path` (`/v1` is added unless the base already ends
/// with it).
pub fn upstream_url(config: &AgentBackendConfig, upstream: Upstream) -> String {
    let base = config
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .unwrap_or(DEFAULT_OPENAI_BASE)
        .trim_end_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/{}", upstream.path())
    } else {
        format!("{base}/v1/{}", upstream.path())
    }
}

/// Upstream auth: the card's key as a bearer token, plus OpenRouter's
/// attribution headers when the endpoint is OpenRouter.
pub fn upstream_headers(
    config: &AgentBackendConfig,
    secret: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut headers = Vec::new();
    if let Some(secret) = secret.map(str::trim).filter(|s| !s.is_empty()) {
        headers.push(("authorization", format!("Bearer {secret}")));
    }
    if config.base_url.as_deref().is_some_and(|b| {
        reqwest::Url::parse(b)
            .ok()
            .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
            .is_some_and(|h| h == "openrouter.ai" || h.ends_with(".openrouter.ai"))
    }) {
        headers.push((
            "http-referer",
            "https://github.com/utensils/claudette".to_string(),
        ));
        headers.push(("x-title", "Claudette".to_string()));
    }
    headers
}

async fn send_upstream(
    up: &Upstreams,
    upstream: Upstream,
    body: &Value,
    stream: bool,
) -> Result<reqwest::Response, GatewayError> {
    let mut request = up
        .client
        .post(upstream_url(&up.config, upstream))
        .json(body);
    for (name, value) in upstream_headers(&up.config, up.secret.as_deref()) {
        request = request.header(name, value);
    }
    if stream {
        request = request.header("accept", "text/event-stream");
    }
    request
        .send()
        .await
        .map_err(|e| GatewayError::internal(format!("OpenAI request failed: {}", e.without_url())))
}

/// Call the upstream, falling back from Responses to Chat Completions when
/// the endpoint has no `/responses` route.
async fn call_upstream(
    up: &Upstreams,
    req: &Value,
    model: &str,
    stream: bool,
) -> Result<(Upstream, reqwest::Response), GatewayError> {
    let mut upstream = if up.chat_only.load(Ordering::Relaxed) {
        Upstream::ChatCompletions
    } else {
        Upstream::Responses
    };
    loop {
        let body = upstream_request(upstream, req, model, stream);
        if let Some(err) = preflight_context(&up.config, model, &body) {
            return Err(err);
        }
        let response = send_upstream(up, upstream, &body, stream).await?;
        let status = response.status().as_u16();
        if upstream == Upstream::Responses && matches!(status, 404 | 405) {
            tracing::info!(target: "claudette::backend", backend_id = %up.config.id, "no /responses route; using chat completions");
            up.chat_only.store(true, Ordering::Relaxed);
            upstream = Upstream::ChatCompletions;
            continue;
        }
        if !(200..300).contains(&status) {
            let text = response.text().await.unwrap_or_default();
            tracing::warn!(target: "claudette::backend", backend_id = %up.config.id, status, body = %super::gateway_translate::truncate_for_error(&text), "gateway upstream error");
            return Err(GatewayError::from_upstream(status, &text));
        }
        return Ok((upstream, response));
    }
}

async fn messages<S: AsyncWrite + Unpin>(
    stream: &mut S,
    up: &Upstreams,
    req: Value,
) -> Result<(), String> {
    let model = match request_model(&up.config, &req) {
        Ok(m) => m,
        Err(e) => {
            let err = GatewayError {
                status: 400,
                message: e,
            };
            return write_json(stream, 400, &err.envelope()).await;
        }
    };
    let wants_stream = req.get("stream").and_then(Value::as_bool).unwrap_or(false);
    let (upstream, response) = match call_upstream(up, &req, &model, wants_stream).await {
        Ok(r) => r,
        Err(err) => return write_json(stream, err.status, &err.envelope()).await,
    };
    if !wants_stream {
        let text = response
            .text()
            .await
            .map_err(|e| format!("upstream body: {e}"))?;
        return match serde_json::from_str::<Value>(&text) {
            Ok(value) => {
                write_json(
                    stream,
                    200,
                    &message_from_upstream(upstream, &model, &value),
                )
                .await
            }
            Err(e) => {
                let err = GatewayError::internal(format!(
                    "Invalid OpenAI response: {e}: {}",
                    super::gateway_translate::truncate_for_error(&text)
                ));
                write_json(stream, err.status, &err.envelope()).await
            }
        };
    }
    pump_stream(stream, upstream, &model, response).await
}

/// Relay an upstream SSE stream as Anthropic SSE (chunked).
async fn pump_stream<S: AsyncWrite + Unpin>(
    stream: &mut S,
    upstream: Upstream,
    model: &str,
    mut response: reqwest::Response,
) -> Result<(), String> {
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        )
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    let mut parser = SseParser::default();
    let mut translator = StreamTranslator::new(upstream, model);
    let mut failure: Option<GatewayError> = None;
    'read: loop {
        let chunk = match response.chunk().await {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                failure = Some(GatewayError::internal(format!(
                    "upstream stream failed: {e}"
                )));
                break;
            }
        };
        for data in parser.push(&chunk) {
            match translator.push(&data) {
                Ok(events) => {
                    let frames: String = events.iter().map(sse_frame).collect();
                    write_chunk(stream, &frames).await?;
                }
                Err(e) => {
                    failure = Some(e);
                    break 'read;
                }
            }
            if translator.finished() {
                break 'read;
            }
        }
    }
    if failure.is_none()
        && !translator.finished()
        && let Some(data) = parser.finish()
    {
        match translator.push(&data) {
            Ok(events) => {
                let frames: String = events.iter().map(sse_frame).collect();
                write_chunk(stream, &frames).await?;
            }
            Err(e) => failure = Some(e),
        }
    }
    let tail = if let Some(err) = failure {
        sse_frame(&err.envelope())
    } else if translator.finished() {
        String::new()
    } else if !translator.can_finish_on_eof() {
        sse_frame(
            &GatewayError::internal("upstream stream ended before protocol completion").envelope(),
        )
    } else {
        let mut events = Vec::new();
        match translator.finish(&mut events) {
            Ok(()) => events.iter().map(sse_frame).collect(),
            Err(err) => sse_frame(&err.envelope()),
        }
    };
    write_chunk(stream, &tail).await?;
    stream
        .write_all(b"0\r\n\r\n")
        .await
        .map_err(|e| format!("write failed: {e}"))?;
    let _ = stream.shutdown().await;
    Ok(())
}

#[cfg(test)]
#[path = "gateway_tests.rs"]
mod tests;
