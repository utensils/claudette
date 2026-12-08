//! The `claudette-doc://` protocol: turns a request into a response that
//! serves exactly one stored version of one document, with the policy from
//! [`super::csp`] and the bridge script injected.
//!
//! The request never names a file. The URL is parsed into a document id (a
//! lowercase UUID) and a version number, and the HTML is fetched through a
//! [`DocumentHtmlSource`] by those two values only. Anything that does not
//! parse is a 404 whose own policy is `default-src 'none'`.
//!
//! URL shapes, both of which reach the handler as `claudette-doc://...`:
//! - macOS and Linux load `claudette-doc://<document-id>/v<number>`.
//! - Windows (WebView2) loads `http://claudette-doc.localhost/<document-id>/v<number>`,
//!   which wry hands to the handler as `claudette-doc://localhost/<document-id>/v<number>`.

use super::csp;

/// The URI scheme name, as registered with the webview.
pub const SCHEME: &str = "claudette-doc";

/// The bridge script, injected into every served document and never stored.
const BRIDGE_JS: &str = include_str!("bridge.js");

/// Where the HTML of a document version comes from. The storage module
/// implements this; tests use a fake.
pub trait DocumentHtmlSource: Send + Sync {
    /// The stored HTML of `version` of `document_id`, or `None` when there is
    /// no such document or version (or it cannot be read).
    fn html(&self, document_id: &str, version: u32) -> Option<String>;
}

/// A source with no documents: every request is a 404.
pub struct NoDocuments;

impl DocumentHtmlSource for NoDocuments {
    fn html(&self, _document_id: &str, _version: u32) -> Option<String> {
        None
    }
}

/// What a document response may load and who may frame it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServePolicy {
    /// CDN hosts allowed for scripts, styles, fonts and images. Invalid
    /// entries are dropped by [`csp::header_policy`].
    pub cdn_hosts: Vec<String>,
    /// App origins allowed to frame a document (`frame-ancestors`).
    pub frame_ancestors: Vec<String>,
}

/// A protocol response, independent of any HTTP crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentResponse {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// The document id and version a request URL names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentRef<'a> {
    pub document_id: &'a str,
    pub version: u32,
}

/// A canonical lowercase hyphenated UUID (`8-4-4-4-12` hex digits).
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

/// `v<number>`: a positive integer without sign or leading zeros that fits
/// in a `u32`.
fn parse_version(segment: &str) -> Option<u32> {
    let digits = segment.strip_prefix('v')?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// Parses a request URI into the document it names, or `None` for anything
/// else: another scheme, a query or fragment, an extra or missing path
/// segment, a non-UUID id, percent-encoding, or a bad version.
pub fn parse_document_url(uri: &str) -> Option<DocumentRef<'_>> {
    let rest = uri.strip_prefix(SCHEME)?.strip_prefix("://")?;
    if rest.contains(['?', '#', '%', '\\']) {
        return None;
    }
    let (authority, path) = rest.split_once('/')?;
    let segments: Vec<&str> = path.split('/').collect();
    let (document_id, version) = match (authority, segments.as_slice()) {
        ("localhost", [id, version]) => (*id, *version),
        (id, [version]) => (id, *version),
        _ => return None,
    };
    if !is_uuid(document_id) {
        return None;
    }
    Some(DocumentRef {
        document_id,
        version: parse_version(version)?,
    })
}

/// A JSON object literal for the bridge, safe to place inside `<script>`.
fn bridge_config(doc: DocumentRef<'_>) -> String {
    serde_json::json!({ "documentId": doc.document_id, "version": doc.version })
        .to_string()
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

/// `html` with the bridge script inserted before the last `</body>` (any
/// case), or appended when there is none.
pub fn inject_bridge(html: &str, doc: DocumentRef<'_>) -> String {
    let script = format!(
        "<script data-claudette-bridge>{}</script>",
        BRIDGE_JS.replace("__CLAUDETTE_BRIDGE_CONFIG__", &bridge_config(doc))
    );
    let lower = html.to_ascii_lowercase();
    match lower.rfind("</body") {
        Some(at) => {
            let mut out = String::with_capacity(html.len() + script.len());
            out.push_str(&html[..at]);
            out.push_str(&script);
            out.push_str(&html[at..]);
            out
        }
        None => format!("{html}{script}"),
    }
}

/// Why documents cannot be shown on this machine. While any of these holds,
/// every request is refused (fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    /// Documents are off on this platform (Windows in v1, D18).
    UnsupportedPlatform,
    /// WebRTC could not be turned off in the app webview.
    WebRtcNotDisabled,
    /// Setup has not decided yet.
    NotInitialized,
}

impl Unavailable {
    /// A stable reason string for logs and the UI.
    pub fn reason(self) -> &'static str {
        match self {
            Unavailable::UnsupportedPlatform => "unsupported_platform",
            Unavailable::WebRtcNotDisabled => "webrtc_not_disabled",
            Unavailable::NotInitialized => "not_initialized",
        }
    }
}

/// Whether documents may be served, given the platform and whether the
/// webview's WebRTC is off.
pub fn availability(platform_supported: bool, webrtc_disabled: bool) -> Result<(), Unavailable> {
    if !platform_supported {
        Err(Unavailable::UnsupportedPlatform)
    } else if !webrtc_disabled {
        Err(Unavailable::WebRtcNotDisabled)
    } else {
        Ok(())
    }
}

fn not_found() -> DocumentResponse {
    let mut headers = csp::security_headers(csp::NOT_FOUND_POLICY);
    headers.push(("Content-Type", "text/plain; charset=utf-8".to_string()));
    DocumentResponse {
        status: 404,
        headers,
        body: b"Not found".to_vec(),
    }
}

/// Serves one request. Only `GET` of a well-formed document URL whose
/// version exists, while documents are available, returns 200; everything
/// else is a 404.
pub fn serve(
    available: Result<(), Unavailable>,
    method: &str,
    uri: &str,
    source: &dyn DocumentHtmlSource,
    policy: &ServePolicy,
) -> DocumentResponse {
    if available.is_err() || method != "GET" {
        return not_found();
    }
    let Some(doc) = parse_document_url(uri) else {
        return not_found();
    };
    let Some(html) = source.html(doc.document_id, doc.version) else {
        return not_found();
    };
    let mut headers = csp::security_headers(&csp::header_policy(
        &policy.cdn_hosts,
        &policy.frame_ancestors,
    ));
    headers.push(("Content-Type", "text/html; charset=utf-8".to_string()));
    DocumentResponse {
        status: 200,
        headers,
        body: inject_bridge(&html, doc).into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const ID: &str = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

    /// Records every lookup and serves one fixed version.
    #[derive(Default)]
    struct FakeSource {
        calls: Mutex<Vec<(String, u32)>>,
    }

    impl DocumentHtmlSource for FakeSource {
        fn html(&self, document_id: &str, version: u32) -> Option<String> {
            self.calls
                .lock()
                .unwrap()
                .push((document_id.to_string(), version));
            (document_id == ID && version == 2)
                .then(|| "<html><body><p>hi</p></body></html>".to_string())
        }
    }

    fn policy() -> ServePolicy {
        ServePolicy {
            cdn_hosts: csp::DEFAULT_CDN_ALLOWLIST
                .iter()
                .map(|h| h.to_string())
                .collect(),
            frame_ancestors: vec!["tauri://localhost".into()],
        }
    }

    fn header<'a>(r: &'a DocumentResponse, name: &str) -> Option<&'a str> {
        r.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn parses_both_platform_shapes() {
        let expected = Some(DocumentRef {
            document_id: ID,
            version: 12,
        });
        assert_eq!(
            parse_document_url(&format!("claudette-doc://{ID}/v12")),
            expected
        );
        assert_eq!(
            parse_document_url(&format!("claudette-doc://localhost/{ID}/v12")),
            expected
        );
    }

    #[test]
    fn rejects_malformed_urls() {
        let bad = [
            format!("claudette-doc://{ID}/v0"),
            format!("claudette-doc://{ID}/v01"),
            format!("claudette-doc://{ID}/v"),
            format!("claudette-doc://{ID}/1"),
            format!("claudette-doc://{ID}/vone"),
            format!("claudette-doc://{ID}/v-1"),
            format!("claudette-doc://{ID}/v+1"),
            format!("claudette-doc://{ID}/v4294967296"),
            format!("claudette-doc://{ID}/v1/"),
            format!("claudette-doc://{ID}/v1/extra"),
            format!("claudette-doc://{ID}/x/v1"),
            format!("claudette-doc://{ID}"),
            format!("claudette-doc://{ID}/"),
            format!("claudette-doc://{ID}/v1?v=2"),
            format!("claudette-doc://{ID}/v1?"),
            format!("claudette-doc://{ID}/v1#x"),
            format!("claudette-doc://{ID}/v1%3Fx"),
            format!("claudette-doc://{}/v1", ID.to_uppercase()),
            format!("claudette-doc://localhost/{ID}/v1/extra"),
            format!("claudette-doc://localhost/{ID}"),
            format!("claudette-doc://localhost/../{ID}/v1"),
            format!("claudette-doc://localhost/{ID}/../v1"),
            "claudette-doc://localhost/%2e%2e/v1".to_string(),
            format!("claudette-doc://other/{ID}/v1"),
            "claudette-doc://../../etc/passwd/v1".to_string(),
            "claudette-doc://..%2f..%2fetc/v1".to_string(),
            "claudette-doc://localhost/..\\..\\x/v1".to_string(),
            "claudette-doc://not-a-uuid/v1".to_string(),
            format!("claudette-doc:{ID}/v1"),
            format!("http://claudette-doc.localhost/{ID}/v1"),
            format!("tauri://localhost/{ID}/v1"),
            String::new(),
        ];
        for url in &bad {
            assert_eq!(parse_document_url(url), None, "{url} should not parse");
        }
    }

    #[test]
    fn serves_the_version_with_policy_headers_and_bridge() {
        let source = FakeSource::default();
        let r = serve(
            Ok(()),
            "GET",
            &format!("claudette-doc://{ID}/v2"),
            &source,
            &policy(),
        );
        assert_eq!(r.status, 200);
        assert_eq!(
            header(&r, "Content-Security-Policy"),
            Some(csp::header_policy(&policy().cdn_hosts, &policy().frame_ancestors).as_str())
        );
        assert_eq!(header(&r, "Content-Type"), Some("text/html; charset=utf-8"));
        assert_eq!(header(&r, "X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(header(&r, "Referrer-Policy"), Some("no-referrer"));
        assert_eq!(header(&r, "Cache-Control"), Some("private, no-store"));
        assert_eq!(
            header(&r, "Permissions-Policy"),
            Some(csp::PERMISSIONS_POLICY)
        );
        let body = String::from_utf8(r.body).unwrap();
        assert!(body.starts_with("<html><body><p>hi</p><script data-claudette-bridge>"));
        assert!(body.ends_with("</script></body></html>"));
        assert!(body.contains(&format!(r#"{{"documentId":"{ID}","version":2}}"#)));
        assert!(!body.contains("__CLAUDETTE_BRIDGE_CONFIG__"));
    }

    #[test]
    fn not_found_responses_carry_a_closed_policy() {
        let source = FakeSource::default();
        for (method, uri) in [
            ("GET", format!("claudette-doc://{ID}/v1")),
            (
                "GET",
                "claudette-doc://ffffffff-ffff-ffff-ffff-ffffffffffff/v2".to_string(),
            ),
            ("GET", format!("claudette-doc://{ID}/v2?x=1")),
            ("GET", format!("claudette-doc://localhost/../{ID}/v2")),
            ("POST", format!("claudette-doc://{ID}/v2")),
            ("HEAD", format!("claudette-doc://{ID}/v2")),
        ] {
            let r = serve(Ok(()), method, &uri, &source, &policy());
            assert_eq!(r.status, 404, "{method} {uri}");
            assert_eq!(
                header(&r, "Content-Security-Policy"),
                Some("default-src 'none'")
            );
            assert_eq!(header(&r, "X-Content-Type-Options"), Some("nosniff"));
            assert_eq!(
                header(&r, "Content-Type"),
                Some("text/plain; charset=utf-8")
            );
            assert_eq!(r.body, b"Not found");
        }
    }

    #[test]
    fn source_sees_only_the_parsed_id_and_version() {
        let source = FakeSource::default();
        serve(
            Ok(()),
            "GET",
            &format!("claudette-doc://localhost/{ID}/v2"),
            &source,
            &policy(),
        );
        serve(
            Ok(()),
            "GET",
            "claudette-doc://localhost/..%2F..%2Fsecret/v2",
            &source,
            &policy(),
        );
        serve(
            Ok(()),
            "GET",
            "claudette-doc://../../etc/v2",
            &source,
            &policy(),
        );
        serve(
            Ok(()),
            "GET",
            &format!("claudette-doc://{ID}/v3"),
            &source,
            &policy(),
        );
        assert_eq!(
            *source.calls.lock().unwrap(),
            vec![(ID.to_string(), 2), (ID.to_string(), 3)]
        );
    }

    #[test]
    fn bridge_goes_before_the_last_body_close_in_any_case() {
        let doc = DocumentRef {
            document_id: ID,
            version: 1,
        };
        let out = inject_bridge("<BODY>a</Body>b</BODY>", doc);
        assert!(out.starts_with("<BODY>a</Body>b<script data-claudette-bridge>"));
        assert!(out.ends_with("</script></BODY>"));
        let bare = inject_bridge("<p>no body</p>", doc);
        assert!(bare.starts_with("<p>no body</p><script data-claudette-bridge>"));
    }

    #[test]
    fn bridge_config_cannot_close_its_script() {
        let config = bridge_config(DocumentRef {
            document_id: "</script><script>alert(1)</script>",
            version: 1,
        });
        assert!(!config.contains('<'));
        assert!(!config.contains('>'));
    }

    #[test]
    fn refuses_every_request_while_unavailable() {
        for reason in [
            Unavailable::UnsupportedPlatform,
            Unavailable::WebRtcNotDisabled,
            Unavailable::NotInitialized,
        ] {
            let source = FakeSource::default();
            let r = serve(
                Err(reason),
                "GET",
                &format!("claudette-doc://{ID}/v2"),
                &source,
                &policy(),
            );
            assert_eq!(r.status, 404, "{reason:?}");
            assert_eq!(
                header(&r, "Content-Security-Policy"),
                Some("default-src 'none'")
            );
            assert!(
                source.calls.lock().unwrap().is_empty(),
                "{reason:?} must not read the store"
            );
        }
    }

    #[test]
    fn unsupported_platform_is_unavailable() {
        assert_eq!(
            availability(false, true),
            Err(Unavailable::UnsupportedPlatform)
        );
        assert_eq!(
            availability(false, false),
            Err(Unavailable::UnsupportedPlatform)
        );
    }

    #[test]
    fn webrtc_left_on_is_unavailable() {
        assert_eq!(
            availability(true, false),
            Err(Unavailable::WebRtcNotDisabled)
        );
        assert_eq!(availability(true, true), Ok(()));
    }

    /// The app's own CSP is what stops a document frame from navigating
    /// itself to another site (the document's policy cannot), so it must
    /// frame exactly the document scheme and nothing else. It lives in the
    /// Tauri config; this test runs in the core crate so CI checks it. Note
    /// that `make dev` serves the UI from Vite without this policy.
    #[test]
    fn app_csp_frames_only_the_document_scheme() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../src-tauri/tauri.conf.json")).unwrap();
        let csp = config["app"]["security"]["csp"].as_str().unwrap();
        let directives: Vec<&str> = csp.split(';').map(str::trim).collect();
        let frame_src: Vec<&&str> = directives
            .iter()
            .filter(|d| d.starts_with("frame-src") || d.starts_with("child-src"))
            .collect();
        assert_eq!(
            frame_src,
            vec![&"frame-src claudette-doc: http://claudette-doc.localhost"]
        );
        assert!(directives.contains(&"default-src 'self'"));
    }

    #[test]
    fn no_documents_source_is_always_not_found() {
        let r = serve(
            Ok(()),
            "GET",
            &format!("claudette-doc://{ID}/v1"),
            &NoDocuments,
            &policy(),
        );
        assert_eq!(r.status, 404);
    }
}
