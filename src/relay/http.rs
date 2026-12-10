//! The HTTP seam under [`super::api::RelayApi`]. Production uses
//! [`ReqwestBackend`]; tests use an in-process fake relay, so no test
//! needs the network.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

/// Largest HTTP response body accepted from a relay by default. Device
/// logs travel over Channels (paged at 1 MiB); the largest HTTP answer is
/// an enrolment poll with the whole log. A request may raise it through
/// [`RequestLimits`] (a private link's blob, §22.4).
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// The default whole-request timeout.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// A secret string (token, poll secret, pipe ticket): zeroed on drop and
/// never shown by `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Self(Zeroizing::new(s.into()))
    }

    /// The secret itself. Only pass it to the relay; never log it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

impl Serialize for Secret {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d).map(Self::new)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    /// Withdrawing a mailbox item (§21.6).
    Delete,
}

/// One request to the relay.
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    /// `Authorization: Bearer <access token>`.
    pub bearer: Option<Secret>,
    /// JSON body. It can carry secrets, so `Debug` never shows it.
    pub body: Option<serde_json::Value>,
    /// A binary body with its content type, sent instead of `body` (page
    /// operations, §22.5). Never shown by `Debug` either.
    pub binary: Option<BinaryBody>,
    /// Per-request timeout and response cap; the defaults when unset.
    pub limits: RequestLimits,
}

/// Limits for one request that differ from the defaults
/// ([`REQUEST_TIMEOUT`], [`MAX_RESPONSE_BYTES`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RequestLimits {
    pub timeout: Option<Duration>,
    pub max_response_bytes: Option<usize>,
}

impl RequestLimits {
    /// For a transfer of `bytes` either way: 30 s plus 1 s per 64 KiB.
    pub fn for_transfer(bytes: usize) -> Duration {
        REQUEST_TIMEOUT + Duration::from_secs((bytes / (64 * 1024)) as u64)
    }
}

/// A binary request body and its `Content-Type`.
#[derive(Clone)]
pub struct BinaryBody {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The origin only: a content-host path holds a page id (§22.1).
        let origin_end = self
            .url
            .find("://")
            .map(|i| i + 3)
            .and_then(|start| self.url[start..].find('/').map(|j| start + j))
            .unwrap_or(self.url.len());
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("origin", &&self.url[..origin_end])
            .finish_non_exhaustive()
    }
}

/// A response: status and raw body.
#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Sends HTTP requests to the relay. `Err` is a transport failure (no
/// answer); an HTTP error status is an `Ok` response.
// async_trait's expansion marks the boxed futures `#[must_use]`, which
// clippy flags as `double_must_use` (same as `crate::transport`).
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait HttpBackend: Send + Sync {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String>;
}

/// [`HttpBackend`] over `reqwest` (rustls, platform roots).
///
/// Redirects are never followed: a redirect would carry the bearer token
/// or the body's secrets to wherever the relay points.
#[derive(Debug, Clone)]
pub struct ReqwestBackend {
    client: reqwest::Client,
}

impl ReqwestBackend {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { client })
    }
}

#[async_trait::async_trait]
impl HttpBackend for ReqwestBackend {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, String> {
        let mut builder = match request.method {
            Method::Get => self.client.get(&request.url),
            Method::Post => self.client.post(&request.url),
            Method::Delete => self.client.delete(&request.url),
        };
        if let Some(token) = &request.bearer {
            builder = builder.bearer_auth(token.expose());
        }
        if let Some(timeout) = request.limits.timeout {
            builder = builder.timeout(timeout);
        }
        let cap = request
            .limits
            .max_response_bytes
            .unwrap_or(MAX_RESPONSE_BYTES);
        if let Some(binary) = request.binary {
            builder = builder
                .header(reqwest::header::CONTENT_TYPE, binary.content_type)
                .body(binary.bytes);
        } else if let Some(body) = &request.body {
            builder = builder.json(body);
        }
        let mut resp = builder
            .send()
            .await
            .map_err(|e| e.without_url().to_string())?;
        let status = resp.status().as_u16();
        if resp.content_length().is_some_and(|n| n > cap as u64) {
            return Err("relay response too large".into());
        }
        // Read chunk by chunk and stop at the cap, so a relay that lies
        // about (or omits) Content-Length cannot make us buffer more.
        let mut body = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| e.without_url().to_string())?
        {
            if body.len() + chunk.len() > cap {
                return Err("relay response too large".into());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(HttpResponse { status, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn secret_debug_is_redacted() {
        let s = Secret::new("crr_supersecret");
        assert!(!format!("{s:?}").contains("supersecret"));
        let req = HttpRequest {
            method: Method::Post,
            url: "https://r/api".into(),
            bearer: Some(Secret::new("cra_tok")),
            body: Some(serde_json::json!({"refresh_token": "crr_x"})),
            binary: Some(BinaryBody {
                content_type: "application/octet-stream",
                bytes: b"bin_secret".to_vec(),
            }),
            limits: RequestLimits::default(),
        };
        let shown = format!("{req:?}");
        assert!(
            shown.contains("https://r") && !shown.contains("/api"),
            "{shown}"
        );
        assert!(
            !shown.contains("cra_tok") && !shown.contains("crr_x") && !shown.contains("bin_secret"),
            "{shown}"
        );
    }

    /// The reqwest backend against a one-shot local HTTP/1.1 responder:
    /// sends the bearer token and JSON body, returns status and body, and
    /// does not follow a redirect.
    #[tokio::test]
    async fn reqwest_backend_sends_bearer_and_never_follows_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            let err_body = r#"{"error":{"code":"token_expired","message":"m"}}"#;
            let responses = [
                format!(
                    "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{err_body}",
                    err_body.len()
                ),
                "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/steal\r\n\
                 content-length: 0\r\nconnection: close\r\n\r\n"
                    .to_string(),
            ];
            for response in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 8192];
                let mut n = 0;
                // Read until the end of headers plus any body we expect.
                loop {
                    let m = sock.read(&mut buf[n..]).await.unwrap();
                    n += m;
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some(idx) = text.find("\r\n\r\n") {
                        let len = text
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if n >= idx + 4 + len {
                            break;
                        }
                    }
                    if m == 0 {
                        break;
                    }
                }
                seen.push(String::from_utf8_lossy(&buf[..n]).to_string());
                sock.write_all(response.as_bytes()).await.unwrap();
                sock.shutdown().await.ok();
            }
            seen
        });
        let backend = ReqwestBackend::new().unwrap();
        let resp = backend
            .send(HttpRequest {
                method: Method::Post,
                url: format!("http://{addr}/api/v1/account"),
                bearer: Some(Secret::new("cra_abc")),
                body: Some(serde_json::json!({"k": "v"})),
                binary: None,
                limits: RequestLimits::default(),
            })
            .await
            .unwrap();
        assert_eq!(resp.status, 401);
        assert!(String::from_utf8_lossy(&resp.body).contains("token_expired"));
        let resp = backend
            .send(HttpRequest {
                method: Method::Get,
                url: format!("http://{addr}/.well-known/claudette-relay"),
                bearer: None,
                body: None,
                binary: None,
                limits: RequestLimits::default(),
            })
            .await
            .unwrap();
        assert_eq!(resp.status, 302, "redirect must be returned, not followed");
        let seen = server.await.unwrap();
        assert!(
            seen[0]
                .to_ascii_lowercase()
                .contains("authorization: bearer cra_abc")
        );
        assert!(seen[0].ends_with("{\"k\":\"v\"}"), "{}", seen[0]);
        assert!(seen[1].starts_with("GET /.well-known/claudette-relay"));
    }

    /// A body without Content-Length that runs past the cap is refused
    /// while streaming, not buffered whole.
    #[tokio::test]
    async fn reqwest_backend_stops_reading_at_the_body_cap() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n")
                .await;
            let chunk = vec![b'x'; 64 * 1024];
            for _ in 0..((MAX_RESPONSE_BYTES / chunk.len()) + 8) {
                if sock.write_all(&chunk).await.is_err() {
                    return;
                }
            }
        });
        let err = ReqwestBackend::new()
            .unwrap()
            .send(HttpRequest {
                method: Method::Get,
                url: format!("http://{addr}/.well-known/claudette-relay"),
                bearer: None,
                body: None,
                binary: None,
                limits: RequestLimits::default(),
            })
            .await
            .unwrap_err();
        assert_eq!(err, "relay response too large");
    }
}
