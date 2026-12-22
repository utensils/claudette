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
//!
//! Documents received through the relay (#1282, D82) have their own
//! namespace in the same sandbox: `claudette-doc://received/<id>/v<number>`
//! (Windows: `claudette-doc://localhost/received/<id>/v<number>`). Their
//! ids are looked up only with [`DocumentHtmlSource::received_html`], never
//! among the user's own documents, and the reverse holds too.
//!
//! The one other thing served is the block kit (rich blocks D3, D12): exactly
//! `claudette-doc://kit/blocks.js` (Windows: `http://claudette-doc.localhost/kit/blocks.js`,
//! reaching the handler as `claudette-doc://localhost/kit/blocks.js`). Every
//! other path is a 404. The kit is a script, never a document: navigation to
//! it is refused ([`navigation_allowed`] only admits document URLs).

use super::csp;

/// The URI scheme name, as registered with the webview.
pub const SCHEME: &str = "claudette-doc";

/// The bridge script, injected into every served document and never stored.
const BRIDGE_JS: &str = include_str!("bridge.js");

/// Where the HTML of a document version comes from.
/// [`super::serve_source::StoreDocuments`] reads the store; tests use a fake.
pub trait DocumentHtmlSource: Send + Sync {
    /// The stored HTML of `version` of `document_id`, or `None` when there is
    /// no such document or version (or it cannot be read).
    fn html(&self, document_id: &str, version: u32) -> Option<String>;

    /// The HTML of `version` of the received document `received_id`
    /// ([`super::received`]), or `None`. A source that holds no received
    /// documents keeps the default.
    fn received_html(&self, _received_id: &str, _version: u32) -> Option<String> {
        None
    }

    /// The stored resources sidecar of that version (#1220), or `None` when
    /// it has none. Served versions without one draw their file-backed
    /// blocks as "not available in this document". No default: a source
    /// that wraps another must forward it, or every resolved file vanishes.
    fn resources(&self, document_id: &str, version: u32) -> Option<String>;

    /// The CDN hosts the response policy allows, read per request so a
    /// Settings change applies to the next load.
    fn cdn_allowlist(&self) -> Vec<String> {
        super::settings::default_cdn_allowlist()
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
    /// How the webview addresses the scheme, which picks the kit's
    /// `script-src` source ([`csp::SchemeShape::current`] in the app).
    pub shape: csp::SchemeShape,
}

/// A protocol response, independent of any HTTP crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentResponse {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// Which documents a URL names: the user's own, or those received
/// through the relay (D82). The two never share a lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Namespace {
    Documents,
    Received,
}

/// The document id and version a request URL names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DocumentRef<'a> {
    pub namespace: Namespace,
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
    let (namespace, document_id, version) = match (authority, segments.as_slice()) {
        ("localhost", ["received", id, version]) | ("received", [id, version]) => {
            (Namespace::Received, *id, *version)
        }
        ("localhost", [id, version]) => (Namespace::Documents, *id, *version),
        (id, [version]) => (Namespace::Documents, id, *version),
        _ => return None,
    };
    if !is_uuid(document_id) {
        return None;
    }
    Some(DocumentRef {
        namespace,
        document_id,
        version: parse_version(version)?,
    })
}

/// Whether `uri` is the block kit, as the handler receives it on any
/// platform: `claudette-doc://kit/blocks.js`, or
/// `claudette-doc://localhost/kit/blocks.js` (what wry hands over for
/// WebView2's `http://claudette-doc.localhost/kit/blocks.js`). Exact match
/// only: no query, fragment, other file, case variant or encoding.
pub fn is_kit_url(uri: &str) -> bool {
    matches!(
        uri.strip_prefix(SCHEME).and_then(|r| r.strip_prefix("://")),
        Some("kit/blocks.js" | "localhost/kit/blocks.js")
    )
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
    inject_bridge_with_resources(html, doc, None)
}

/// [`inject_bridge`], with the version's block resources (the stored
/// sidecar, #1220) placed just before the bridge as the element the kit
/// reads ([`super::resources::resources_element`], escaped so file content
/// cannot close it). Nothing is added for `None` or a sidecar that is not
/// a JSON object.
pub fn inject_bridge_with_resources(
    html: &str,
    doc: DocumentRef<'_>,
    resources: Option<&str>,
) -> String {
    let mut script = resources
        .and_then(super::resources::resources_element)
        .unwrap_or_default();
    script.push_str(&format!(
        "<script data-claudette-bridge>{}</script>",
        BRIDGE_JS.replace("__CLAUDETTE_BRIDGE_CONFIG__", &bridge_config(doc))
    ));
    insert_before_body_close(html, &script)
}

/// `html` with `snippet` inserted before the last `</body>` (any case), or
/// appended when there is none.
pub(crate) fn insert_before_body_close(html: &str, snippet: &str) -> String {
    let lower = html.to_ascii_lowercase();
    match lower.rfind("</body") {
        Some(at) => {
            let mut out = String::with_capacity(html.len() + snippet.len());
            out.push_str(&html[..at]);
            out.push_str(snippet);
            out.push_str(&html[at..]);
            out
        }
        None => format!("{html}{snippet}"),
    }
}

/// Whether a webview navigation to `url` may proceed. Tauri calls this for
/// every frame in the app webview (on macOS and Linux) but does not say
/// which frame, so the rule is the union of what any frame may load:
///
/// - the app itself (`app_origins`, each `scheme://host[:port]`);
/// - a well-formed document URL (the iframe loading a document);
/// - `about:blank` and `about:srcdoc` (empty and `srcdoc` child frames).
///
/// Everything else is denied: a document frame navigating itself to the
/// network (including `data:` and `blob:`), and the app being navigated
/// away to any other site. A document that ends up as the top-level page is
/// stopped separately, by the all-frames script.
pub fn navigation_allowed<S: AsRef<str>>(url: &str, app_origins: &[S]) -> bool {
    if url == "about:blank" || url == "about:srcdoc" || url.starts_with("about:blank#") {
        return true;
    }
    if parse_document_url(url).is_some() {
        return true;
    }
    app_origins.iter().any(|origin| {
        let origin = origin.as_ref();
        !origin.is_empty()
            && url
                .strip_prefix(origin)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    })
}

/// The origins the app itself is served from: `tauri://localhost` in macOS
/// and Linux builds, `http(s)://tauri.localhost` only on Windows (WebView2),
/// plus the dev server's origin in dev builds. Used for `frame-ancestors`
/// (defence in depth; WKWebView does not enforce it for this scheme, see
/// [`csp`]) and as the app's half of [`navigation_allowed`].
pub fn app_origins(windows: bool, dev_origin: Option<&str>) -> Vec<String> {
    let mut origins = if windows {
        vec![
            "http://tauri.localhost".to_string(),
            "https://tauri.localhost".to_string(),
        ]
    } else {
        vec!["tauri://localhost".to_string()]
    };
    if let Some(origin) = dev_origin.filter(|o| !o.is_empty() && *o != "null") {
        origins.push(origin.to_string());
    }
    origins
}

/// The script injected at document start into every frame of the app
/// webview (macOS and Linux). See the comments in the file.
pub const FRAME_GUARD_JS: &str = include_str!("frame_guard.js");

/// The content rule installed in the app webview on macOS
/// (`WKContentRuleList`) and Linux (`WebKitUserContentFilter`): block every
/// `ping` load. In WebKit that covers `<a ping>` and the connections
/// `<link rel=preconnect>` and `rel=dns-prefetch` open, none of which the
/// document's CSP governs. (`navigator.sendBeacon` is not a `ping` load
/// everywhere; it is governed by the document's `connect-src`.) It is not
/// scoped to document frames (no `if-frame-url`), because a document can
/// create frames with other URLs. The app makes no ping loads itself.
pub const BLOCK_PING_RULES: &str =
    r#"[{"trigger":{"url-filter":".*","resource-type":["ping"]},"action":{"type":"block"}}]"#;

/// The identifier the compiled rule list is stored under.
pub const BLOCK_PING_RULES_ID: &str = "claudette-doc-block-ping-v1";

/// Why documents cannot be shown on this machine. While any of these holds,
/// every request is refused (fail closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    /// Documents are off on this platform (Windows in v1, D18).
    UnsupportedPlatform,
    /// WebRTC could not be turned off in the app webview.
    WebRtcNotDisabled,
    /// The content rule that blocks `ping` loads (`<a ping>`, preconnect,
    /// DNS prefetch) could not be installed in the app webview.
    PingNotBlocked,
    /// Setup has not decided yet.
    NotInitialized,
}

impl Unavailable {
    /// A stable reason string for logs and the UI.
    pub fn reason(self) -> &'static str {
        match self {
            Unavailable::UnsupportedPlatform => "unsupported_platform",
            Unavailable::WebRtcNotDisabled => "webrtc_not_disabled",
            Unavailable::PingNotBlocked => "ping_not_blocked",
            Unavailable::NotInitialized => "not_initialized",
        }
    }
}

/// What setup managed to switch off in the app webview. Documents are
/// served only when every field is `true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WebviewHardening {
    /// WebRTC is off in every frame.
    pub webrtc_disabled: bool,
    /// `ping` loads are blocked in every frame.
    pub pings_blocked: bool,
}

/// Whether documents may be served, given the platform and what setup
/// switched off in the app webview.
pub fn availability(
    platform_supported: bool,
    hardening: WebviewHardening,
) -> Result<(), Unavailable> {
    if !platform_supported {
        Err(Unavailable::UnsupportedPlatform)
    } else if !hardening.webrtc_disabled {
        Err(Unavailable::WebRtcNotDisabled)
    } else if !hardening.pings_blocked {
        Err(Unavailable::PingNotBlocked)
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

/// The label of the only webview that may load documents.
pub const MAIN_WEBVIEW: &str = "main";

/// The block kit as a script response: the closed policy and the other
/// security headers every response carries, and a JavaScript type (with
/// `nosniff`, the type is what lets it run).
fn kit_response(kit: &str) -> DocumentResponse {
    let mut headers = csp::security_headers(csp::NOT_FOUND_POLICY);
    headers.push(("Content-Type", "text/javascript; charset=utf-8".to_string()));
    DocumentResponse {
        status: 200,
        headers,
        body: kit.as_bytes().to_vec(),
    }
}

/// Serves one request made by the webview labelled `webview_label`. Only
/// `GET` of a well-formed document URL whose version exists, or of the block
/// kit when `kit` is present, from the main webview, while documents are
/// available, returns 200; everything else is a 404. This is the only
/// public entry point, so the webview check cannot be skipped by a caller.
pub fn serve_request(
    webview_label: &str,
    available: Result<(), Unavailable>,
    method: &str,
    uri: &str,
    source: &dyn DocumentHtmlSource,
    policy: &ServePolicy,
    kit: Option<&str>,
) -> DocumentResponse {
    if webview_label != MAIN_WEBVIEW {
        return not_found();
    }
    serve(available, method, uri, source, policy, kit)
}

fn serve(
    available: Result<(), Unavailable>,
    method: &str,
    uri: &str,
    source: &dyn DocumentHtmlSource,
    policy: &ServePolicy,
    kit: Option<&str>,
) -> DocumentResponse {
    if available.is_err() || method != "GET" {
        return not_found();
    }
    if is_kit_url(uri) {
        return match kit {
            Some(kit) if !kit.is_empty() => kit_response(kit),
            _ => not_found(),
        };
    }
    let Some(doc) = parse_document_url(uri) else {
        return not_found();
    };
    let html = match doc.namespace {
        Namespace::Documents => source.html(doc.document_id, doc.version),
        Namespace::Received => source.received_html(doc.document_id, doc.version),
    };
    let Some(html) = html else {
        return not_found();
    };
    // A received document has no resources sidecar, and its id is never
    // looked up among the user's own documents (D82).
    let resources = match doc.namespace {
        Namespace::Documents => source.resources(doc.document_id, doc.version),
        Namespace::Received => None,
    };
    let mut headers = csp::security_headers(&csp::header_policy(
        &policy.cdn_hosts,
        &policy.frame_ancestors,
        policy.shape,
    ));
    headers.push(("Content-Type", "text/html; charset=utf-8".to_string()));
    DocumentResponse {
        status: 200,
        headers,
        body: inject_bridge_with_resources(&html, doc, resources.as_deref()).into_bytes(),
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

        fn resources(&self, _document_id: &str, _version: u32) -> Option<String> {
            None
        }
    }

    fn policy() -> ServePolicy {
        ServePolicy {
            cdn_hosts: crate::documents::settings::DEFAULT_CDN_ALLOWLIST
                .iter()
                .map(|h| h.to_string())
                .collect(),
            frame_ancestors: vec!["tauri://localhost".into()],
            shape: csp::SchemeShape::Custom,
        }
    }

    const KIT: &str = "/* kit */";

    fn header<'a>(r: &'a DocumentResponse, name: &str) -> Option<&'a str> {
        r.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn parses_both_platform_shapes() {
        let expected = Some(DocumentRef {
            namespace: Namespace::Documents,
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
    fn received_documents_have_their_own_namespace() {
        let expected = Some(DocumentRef {
            namespace: Namespace::Received,
            document_id: ID,
            version: 3,
        });
        assert_eq!(
            parse_document_url(&format!("claudette-doc://received/{ID}/v3")),
            expected
        );
        assert_eq!(
            parse_document_url(&format!("claudette-doc://localhost/received/{ID}/v3")),
            expected
        );
        assert_eq!(
            parse_document_url(&crate::documents::received::received_document_url(ID, 3)),
            expected
        );
        for bad in [
            format!("claudette-doc://received/{ID}"),
            format!("claudette-doc://received/{ID}/v3/x"),
            format!("claudette-doc://received/x/{ID}/v3"),
            format!("claudette-doc://localhost/received/{ID}"),
            "claudette-doc://received/not-a-uuid/v1".to_string(),
        ] {
            assert_eq!(parse_document_url(&bad), None, "{bad}");
        }
        assert!(navigation_allowed(
            &format!("claudette-doc://received/{ID}/v3"),
            &["tauri://localhost"]
        ));
    }

    /// A received id is never looked up among the user's documents, nor a
    /// document id among received ones (D82).
    #[test]
    fn the_two_namespaces_never_share_a_lookup() {
        struct Split;
        impl DocumentHtmlSource for Split {
            fn html(&self, id: &str, _v: u32) -> Option<String> {
                (id == ID).then(|| "<p>mine</p>".to_string())
            }
            fn received_html(&self, id: &str, _v: u32) -> Option<String> {
                (id == "1b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f").then(|| "<p>theirs</p>".to_string())
            }
            // Only the user's own documents have a resources sidecar: a
            // received id asking for one is a cross-namespace lookup.
            fn resources(&self, id: &str, _v: u32) -> Option<String> {
                assert_eq!(id, ID, "resources looked up for a received id");
                Some("{}".to_string())
            }
        }
        let get = |url: String| serve(Ok(()), "GET", &url, &Split, &policy(), Some(KIT));
        let attr = crate::documents::block_resources::RESOURCES_ATTR;
        let mine = get(format!("claudette-doc://{ID}/v1"));
        assert_eq!(mine.status, 200);
        // The user's own document carries its sidecar, so the check on the
        // received body below is not vacuous.
        assert!(String::from_utf8_lossy(&mine.body).contains(attr));
        assert_eq!(get(format!("claudette-doc://received/{ID}/v1")).status, 404);
        let theirs = "1b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";
        let r = get(format!("claudette-doc://received/{theirs}/v1"));
        assert_eq!(r.status, 200);
        let body = String::from_utf8_lossy(&r.body);
        assert!(body.contains("theirs"));
        assert!(
            !body.contains("data-claudette-block-resources"),
            "a received document was served a block-resources element"
        );
        assert!(header(&r, "Content-Security-Policy").is_some());
        assert_eq!(get(format!("claudette-doc://{theirs}/v1")).status, 404);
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
            Some(KIT),
        );
        assert_eq!(r.status, 200);
        assert_eq!(
            header(&r, "Content-Security-Policy"),
            Some(
                csp::header_policy(
                    &policy().cdn_hosts,
                    &policy().frame_ancestors,
                    policy().shape
                )
                .as_str()
            )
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
            let r = serve(Ok(()), method, &uri, &source, &policy(), Some(KIT));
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
            Some(KIT),
        );
        serve(
            Ok(()),
            "GET",
            "claudette-doc://localhost/..%2F..%2Fsecret/v2",
            &source,
            &policy(),
            Some(KIT),
        );
        serve(
            Ok(()),
            "GET",
            "claudette-doc://../../etc/v2",
            &source,
            &policy(),
            Some(KIT),
        );
        serve(
            Ok(()),
            "GET",
            &format!("claudette-doc://{ID}/v3"),
            &source,
            &policy(),
            Some(KIT),
        );
        assert_eq!(
            *source.calls.lock().unwrap(),
            vec![(ID.to_string(), 2), (ID.to_string(), 3)]
        );
    }

    #[test]
    fn bridge_goes_before_the_last_body_close_in_any_case() {
        let doc = DocumentRef {
            namespace: Namespace::Documents,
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
            namespace: Namespace::Documents,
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
            Unavailable::PingNotBlocked,
            Unavailable::NotInitialized,
        ] {
            let source = FakeSource::default();
            let r = serve(
                Err(reason),
                "GET",
                &format!("claudette-doc://{ID}/v2"),
                &source,
                &policy(),
                Some(KIT),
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

    const HARDENED: WebviewHardening = WebviewHardening {
        webrtc_disabled: true,
        pings_blocked: true,
    };

    #[test]
    fn unsupported_platform_is_unavailable() {
        assert_eq!(
            availability(false, HARDENED),
            Err(Unavailable::UnsupportedPlatform)
        );
        assert_eq!(
            availability(false, WebviewHardening::default()),
            Err(Unavailable::UnsupportedPlatform)
        );
    }

    #[test]
    fn webrtc_left_on_is_unavailable() {
        let hardening = WebviewHardening {
            webrtc_disabled: false,
            ..HARDENED
        };
        assert_eq!(
            availability(true, hardening),
            Err(Unavailable::WebRtcNotDisabled)
        );
    }

    #[test]
    fn pings_left_on_is_unavailable() {
        let hardening = WebviewHardening {
            pings_blocked: false,
            ..HARDENED
        };
        assert_eq!(
            availability(true, hardening),
            Err(Unavailable::PingNotBlocked)
        );
        assert_eq!(availability(true, HARDENED), Ok(()));
    }

    /// Fails if the main-webview check in `serve_request` is removed.
    #[test]
    fn only_the_main_webview_is_served() {
        let uri = format!("claudette-doc://{ID}/v2");
        let source = FakeSource::default();
        let ok = serve_request(
            MAIN_WEBVIEW,
            Ok(()),
            "GET",
            &uri,
            &source,
            &policy(),
            Some(KIT),
        );
        assert_eq!(ok.status, 200);
        for label in ["", "other", "Main", "main ", "popup"] {
            let source = FakeSource::default();
            let r = serve_request(label, Ok(()), "GET", &uri, &source, &policy(), Some(KIT));
            assert_eq!(r.status, 404, "{label:?}");
            assert_eq!(
                header(&r, "Content-Security-Policy"),
                Some("default-src 'none'")
            );
            assert!(
                source.calls.lock().unwrap().is_empty(),
                "{label:?} must not read the store"
            );
        }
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
        assert_eq!(frame_src, vec![&"frame-src claudette-doc:"]);
        assert!(directives.contains(&"default-src 'self'"));
    }

    const ORIGINS: [&str; 2] = ["tauri://localhost", "http://localhost:14253"];

    #[test]
    fn navigation_allows_the_app_documents_and_empty_frames() {
        for url in [
            "tauri://localhost",
            "tauri://localhost/",
            "tauri://localhost/index.html?x=1#y",
            "http://localhost:14253/",
            "about:blank",
            "about:srcdoc",
            &format!("claudette-doc://{ID}/v3"),
        ] {
            assert!(navigation_allowed(url, &ORIGINS), "{url} should be allowed");
        }
    }

    #[test]
    fn navigation_denies_everything_else() {
        for url in [
            "https://example.com/",
            "http://127.0.0.1:18765/self-nav?d=secret",
            "http://localhost:14254/",
            "http://localhost:142530/",
            "tauri://localhost.evil.com/",
            "tauri://localhostx/",
            "http://tauri.localhost.evil.com/",
            "data:text/html,<p>x",
            "blob:tauri://localhost/0b8f5c1e",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "about:config",
            "claudette-doc://not-a-uuid/v1",
            &format!("claudette-doc://{ID}/v1?x=1"),
            "http://claudette-doc.localhost/x/v1",
            "http://tauri.localhost/",
            "https://tauri.localhost/",
            "",
        ] {
            assert!(!navigation_allowed(url, &ORIGINS), "{url} should be denied");
        }
        assert!(!navigation_allowed("tauri://localhost/", &[""]));
    }

    #[test]
    fn windows_origins_only_on_windows() {
        let unix = app_origins(false, None);
        assert_eq!(unix, vec!["tauri://localhost".to_string()]);
        for url in [
            "http://tauri.localhost/",
            "https://tauri.localhost/",
            "http://claudette-doc.localhost/0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f/v1",
        ] {
            assert!(
                !navigation_allowed(url, &unix),
                "{url} allowed on macOS/Linux"
            );
        }
        let windows = app_origins(true, None);
        assert!(windows.contains(&"http://tauri.localhost".to_string()));
        assert!(windows.contains(&"https://tauri.localhost".to_string()));
        assert!(!windows.contains(&"tauri://localhost".to_string()));

        let dev = app_origins(false, Some("http://localhost:14253"));
        assert_eq!(
            dev.last().map(String::as_str),
            Some("http://localhost:14253")
        );
        assert_eq!(app_origins(false, Some("null")), unix);
        assert_eq!(app_origins(false, Some("")), unix);
    }

    /// The guard script must keep its three parts: it acts only in child
    /// frames, it replaces `ipc` with a non-configurable `undefined`, and it
    /// pins the wrapper so garbage collection cannot bring `ipc` back. It
    /// must also stop a document loaded as the top-level page.
    #[test]
    fn frame_guard_keeps_its_protections() {
        let js: String = FRAME_GUARD_JS
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let compact: String = js.split_whitespace().collect();
        for needle in [
            "if(window!==window.top){",
            "Object.defineProperty(handlers,\"ipc\",{value:undefined,writable:false,configurable:false,});",
            "Object.defineProperty(window,Symbol(),{value:[w,handlers],writable:false,configurable:false,",
            "location.protocol===\"claudette-doc:\"",
            "window.stop();",
            "location.replace(\"about:blank\");",
        ] {
            assert!(compact.contains(needle), "frame guard lost: {needle}");
        }
    }

    /// One rule: block every `ping` load, everywhere. A frame-url scope
    /// would miss frames a document creates with other URLs.
    #[test]
    fn ping_rule_blocks_every_ping_load() {
        let rules: serde_json::Value = serde_json::from_str(BLOCK_PING_RULES).unwrap();
        let rules = rules.as_array().unwrap();
        assert_eq!(rules.len(), 1);
        let rule = &rules[0];
        assert_eq!(rule["action"], serde_json::json!({ "type": "block" }));
        let trigger = rule["trigger"].as_object().unwrap();
        assert_eq!(trigger["url-filter"], ".*");
        assert_eq!(trigger["resource-type"], serde_json::json!(["ping"]));
        let keys: Vec<&str> = trigger.keys().map(String::as_str).collect();
        assert_eq!(keys.len(), 2, "unexpected trigger keys: {keys:?}");
    }

    fn repo_file(path: &str) -> String {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        std::fs::read_to_string(root.join(path)).unwrap()
    }

    /// The protections exist only if setup wires them: the scheme and the
    /// isolation plugin are registered, setup decides availability, and on
    /// both platforms hardening installs the ping rule. Fails if any of
    /// those calls is removed.
    #[test]
    fn setup_wires_the_protections() {
        let main = repo_file("src-tauri/src/main.rs");
        assert!(main.contains("doc_protocol::register(builder, "));
        assert!(main.contains("doc_protocol::init_availability(app.handle())"));

        let host = repo_file("src-tauri/src/doc_protocol.rs");
        for needle in [
            "let builder = builder.plugin(isolation_plugin());",
            ".js_init_script_on_all_frames(protocol::FRAME_GUARD_JS)",
            "protocol::navigation_allowed(url.as_str(), &app_origins(webview.app_handle()))",
            "protocol::serve_request(",
            "crate::doc_kit::kit_js",
            "macos::harden(webview.inner(),",
            "linux::harden(&webview.inner(),",
            "install_ping_block(controller, move |pings_blocked| {",
            "let installed = install_ping_block(",
            "addContentRuleList: list",
            "webkit_user_content_manager_add_filter(manager, filter)",
            "_setPeerConnectionEnabled: NO",
        ] {
            assert!(host.contains(needle), "setup lost: {needle}");
        }
    }

    /// Only a document frame may load a document. wry tells the navigation
    /// guard nothing about which frame navigates, and WKWebView sends no
    /// `Sec-Fetch-Dest` (or any other frame signal) on custom-scheme
    /// requests, so the host cannot refuse a top-level document load; the
    /// guard script stops one in the page. This pins the other half: the UI
    /// mentions the scheme only where it builds the frame's `src`, so the
    /// app never puts a document URL in its own location.
    /// Whether UI code mentions the document scheme: the custom scheme
    /// (`claudette-doc:`) or the WebView2 host (`claudette-doc.localhost`).
    /// A longer name that merely starts with it (the chat's
    /// `claudette-document-ref` tag) does not count.
    fn mentions_document_scheme(code: &str) -> bool {
        code.contains("claudette-doc:") || code.contains("claudette-doc.")
    }

    #[test]
    fn only_the_frame_builds_document_urls_in_the_ui() {
        assert!(mentions_document_scheme("claudette-doc://x/v1"));
        assert!(mentions_document_scheme("http://claudette-doc.localhost/x"));
        assert!(!mentions_document_scheme("<claudette-document-ref>"));

        fn walk(dir: &std::path::Path, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                if path.is_dir() {
                    walk(&path, hits);
                } else if (name.ends_with(".ts") || name.ends_with(".tsx"))
                    && !name.contains(".test.")
                    && !name.contains(".test-util.")
                {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code: String = text
                        .lines()
                        .filter(|l| {
                            let t = l.trim_start();
                            !(t.starts_with("//") || t.starts_with('*') || t.starts_with("/*"))
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if mentions_document_scheme(&code) {
                        hits.push(path.display().to_string());
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/src");
        let mut hits = Vec::new();
        walk(&root, &mut hits);
        assert_eq!(
            hits.len(),
            1,
            "document URLs built outside the frame: {hits:?}"
        );
        assert!(hits[0].ends_with("components/documents/documentFrameMessages.ts"));
        let builder = repo_file("src/ui/src/components/documents/documentFrameMessages.ts");
        assert!(
            !builder.contains("location"),
            "the src builder must not navigate"
        );
    }

    /// A sandboxed document needs `allow-popups` (spec), and popups stay
    /// harmless only because no webview has a new-window handler: wry then
    /// returns no window for `window.open` and `target=_blank`. Adding one
    /// would hand documents a way to open new webviews; it needs a security
    /// review of the document isolation first.
    #[test]
    fn no_new_window_handler_is_registered() {
        fn walk(dir: &std::path::Path, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, hits);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for needle in [
                        "on_new_window",
                        "new_window_req_handler",
                        "NewWindowResponse",
                    ] {
                        if text.contains(needle) {
                            hits.push(format!("{}: {needle}", path.display()));
                        }
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut hits = Vec::new();
        walk(&root.join("src-tauri/src"), &mut hits);
        assert!(hits.is_empty(), "new-window handler found: {hits:?}");
    }

    #[test]
    fn kit_url_is_exact_on_both_shapes() {
        assert!(is_kit_url("claudette-doc://kit/blocks.js"));
        assert!(is_kit_url("claudette-doc://localhost/kit/blocks.js"));
        for bad in [
            "claudette-doc://kit/blocks.js?x=1",
            "claudette-doc://kit/blocks.js#x",
            "claudette-doc://kit/other.js",
            "claudette-doc://kit/blocks.js/",
            "claudette-doc://kit/Blocks.js",
            "claudette-doc://KIT/blocks.js",
            "claudette-doc://kit/blocks%2ejs",
            "claudette-doc://kit/../kit/blocks.js",
            "claudette-doc://kit/",
            "claudette-doc://kit",
            "claudette-doc://localhost/kit/other.js",
            "claudette-doc://other/kit/blocks.js",
            "http://claudette-doc.localhost/kit/blocks.js",
            "claudette-doc:kit/blocks.js",
            "",
        ] {
            assert!(!is_kit_url(bad), "{bad} should not be the kit");
        }
    }

    fn get(uri: &str, kit: Option<&str>) -> DocumentResponse {
        serve(Ok(()), "GET", uri, &FakeSource::default(), &policy(), kit)
    }

    #[test]
    fn serves_the_kit_as_javascript_with_the_security_headers() {
        for uri in [
            "claudette-doc://kit/blocks.js",
            "claudette-doc://localhost/kit/blocks.js",
        ] {
            let r = get(uri, Some(KIT));
            assert_eq!(r.status, 200, "{uri}");
            assert_eq!(r.body, KIT.as_bytes());
            let mut expected = csp::security_headers(csp::NOT_FOUND_POLICY);
            expected.push(("Content-Type", "text/javascript; charset=utf-8".to_string()));
            assert_eq!(r.headers, expected);
        }
    }

    #[test]
    fn every_other_kit_path_and_a_missing_kit_are_not_found() {
        for uri in [
            "claudette-doc://kit/other.js",
            "claudette-doc://kit/blocks.js?v=2",
            "claudette-doc://localhost/kit/blocks.css",
        ] {
            assert_eq!(get(uri, Some(KIT)).status, 404, "{uri}");
        }
        assert_eq!(get("claudette-doc://kit/blocks.js", None).status, 404);
        assert_eq!(get("claudette-doc://kit/blocks.js", Some("")).status, 404);
        // Refused like a document while unavailable, for another method, or
        // from another webview.
        let source = FakeSource::default();
        let uri = "claudette-doc://kit/blocks.js";
        assert_eq!(
            serve(
                Err(Unavailable::NotInitialized),
                "GET",
                uri,
                &source,
                &policy(),
                Some(KIT)
            )
            .status,
            404
        );
        assert_eq!(
            serve(Ok(()), "POST", uri, &source, &policy(), Some(KIT)).status,
            404
        );
        assert_eq!(
            serve_request("other", Ok(()), "GET", uri, &source, &policy(), Some(KIT)).status,
            404
        );
    }

    /// A frame may load the kit as a script but never navigate to it.
    #[test]
    fn navigation_to_the_kit_is_denied() {
        for url in [
            "claudette-doc://kit/blocks.js",
            "claudette-doc://localhost/kit/blocks.js",
            "http://claudette-doc.localhost/kit/blocks.js",
        ] {
            assert!(!navigation_allowed(url, &ORIGINS), "{url}");
        }
    }

    #[test]
    fn a_served_document_admits_the_kit_script_for_its_shape() {
        let source = FakeSource::default();
        for (shape, token) in [
            (csp::SchemeShape::Custom, "claudette-doc://kit/blocks.js"),
            (
                csp::SchemeShape::WebView2,
                "http://claudette-doc.localhost/kit/blocks.js",
            ),
        ] {
            let p = ServePolicy { shape, ..policy() };
            let r = serve(
                Ok(()),
                "GET",
                &format!("claudette-doc://{ID}/v2"),
                &source,
                &p,
                None,
            );
            let csp = header(&r, "Content-Security-Policy").unwrap();
            let script = csp
                .split("; ")
                .find(|d| d.starts_with("script-src"))
                .unwrap();
            assert!(script.split(' ').any(|t| t == token), "{script}");
        }
    }

    /// A source with no documents.
    struct NoDocuments;

    impl DocumentHtmlSource for NoDocuments {
        fn html(&self, _document_id: &str, _version: u32) -> Option<String> {
            None
        }

        fn resources(&self, _document_id: &str, _version: u32) -> Option<String> {
            None
        }
    }

    #[test]
    fn no_documents_source_is_always_not_found() {
        let r = serve(
            Ok(()),
            "GET",
            &format!("claudette-doc://{ID}/v1"),
            &NoDocuments,
            &policy(),
            None,
        );
        assert_eq!(r.status, 404);
    }
}
