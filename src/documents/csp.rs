//! Content-Security-Policy and response headers for agent-written documents.
//!
//! Documents are untrusted HTML and JavaScript. They are served from the
//! `claudette-doc://` scheme into a frame sandboxed with exactly
//! [`SANDBOX`] (no `allow-same-origin`, so the frame's origin is opaque).
//! The policy here closes every network path (`connect-src 'none'`,
//! `form-action 'none'`, no image or font hosts beyond the CDN allowlist),
//! repeats the sandbox as a CSP directive so it applies even if the URL is
//! loaded without the iframe attribute, and names the app's own origins in
//! `frame-ancestors`. WKWebView was observed not to enforce `frame-ancestors`
//! on a custom-scheme response (even `'none'` still framed), so it is defence
//! in depth there; what keeps other pages from framing a document is that
//! only the app's webview can resolve `claudette-doc://` at all.
//!
//! Both the protocol handler and HTML export build their policy here, so the
//! two cannot drift apart. The allowlist and its host rule (D5) belong to
//! [`super::settings`]; every host is checked again here before it reaches
//! a header, because a bad entry (a scheme, a port, a path, a wildcard,
//! whitespace, `;` or `'`) would let it rewrite the policy.

/// The iframe `sandbox` attribute and the CSP `sandbox` directive. Never add
/// `allow-same-origin` (it would give the document the parent's privileges if
/// the origins ever matched) or `allow-forms`.
pub const SANDBOX: &str = "allow-scripts allow-popups";

use super::scan::{KIT_BLOCKS_URL, KIT_BLOCKS_URL_WINDOWS};
use super::settings::is_valid_host;

/// How the webview addresses the `claudette-doc` scheme, which decides the
/// one `script-src` source that admits the block kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemeShape {
    /// macOS and Linux: `claudette-doc://kit/blocks.js`.
    Custom,
    /// Windows (WebView2): `http://claudette-doc.localhost/kit/blocks.js`.
    WebView2,
}

impl SchemeShape {
    /// The shape this build's webview uses.
    pub fn current() -> Self {
        if cfg!(windows) {
            SchemeShape::WebView2
        } else {
            SchemeShape::Custom
        }
    }

    /// The kit's URL in this shape. As a CSP source it is a host source with
    /// a full path, so it matches exactly that one URL (CSP3 path matching:
    /// a path not ending in `/` must equal the request path).
    pub fn kit_url(self) -> &'static str {
        match self {
            SchemeShape::Custom => KIT_BLOCKS_URL,
            SchemeShape::WebView2 => KIT_BLOCKS_URL_WINDOWS,
        }
    }
}

/// The policy on every response that is not a document (404s, refusals).
pub const NOT_FOUND_POLICY: &str = "default-src 'none'";

/// Sent with every response so a document cannot ask for powerful features.
pub const PERMISSIONS_POLICY: &str =
    "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()";

/// Whether `origin` is a plain `scheme://host[:port]` app origin that is safe
/// to place in `frame-ancestors`.
fn is_valid_frame_ancestor(origin: &str) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    let scheme_ok = scheme
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase())
        && scheme.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'+' || b == b'-' || b == b'.'
        });
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let host_ok = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-');
    let port_ok =
        port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    scheme_ok && host_ok && port_ok
}

/// The valid, de-duplicated CDN hosts from `hosts`, in order, as
/// `https://<host>` sources.
fn cdn_sources<S: AsRef<str>>(hosts: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for host in hosts {
        let host = host.as_ref();
        if is_valid_host(host) {
            let source = format!("https://{host}");
            if !out.contains(&source) {
                out.push(source);
            }
        }
    }
    out
}

fn directive(name: &str, sources: &[&str], cdns: &[String], trailing: &[&str]) -> String {
    let mut parts: Vec<&str> = vec![name];
    parts.extend_from_slice(sources);
    parts.extend(cdns.iter().map(String::as_str));
    parts.extend_from_slice(trailing);
    parts.join(" ")
}

/// The fetch directives. `kit` is the block kit's URL when the policy is
/// for a served document; an exported file inlines the kit and passes `None`.
fn fetch_directives(cdns: &[String], kit: Option<&str>) -> Vec<String> {
    let mut script_sources = vec!["'unsafe-inline'", "'unsafe-eval'"];
    script_sources.extend(kit);
    vec![
        "default-src 'none'".to_string(),
        directive("script-src", &script_sources, cdns, &[]),
        directive(
            "style-src",
            &["'unsafe-inline'"],
            cdns,
            &["https://fonts.googleapis.com"],
        ),
        directive("font-src", &["data:"], cdns, &["https://fonts.gstatic.com"]),
        directive("img-src", &["data:", "blob:"], cdns, &[]),
        "media-src data: blob:".to_string(),
        "connect-src 'none'".to_string(),
        "form-action 'none'".to_string(),
        "base-uri 'none'".to_string(),
        // CSP3 `webrtc` directive. No engine is documented as honouring it
        // yet, and unknown directives are ignored, so it is defence in depth
        // only; the app also turns WebRTC off in the webview.
        "webrtc 'block'".to_string(),
    ]
}

/// The policy sent as the `Content-Security-Policy` header of a served
/// document (D5).
///
/// `cdn_hosts` is the allowlist; entries failing [`is_valid_host`] are
/// dropped. `frame_ancestors` are the app origins allowed to frame the
/// document; malformed entries are dropped, and an empty list becomes
/// `'none'`. `shape` picks the one `script-src` source for the block kit
/// ([`SchemeShape::kit_url`]).
pub fn header_policy<S: AsRef<str>, O: AsRef<str>>(
    cdn_hosts: &[S],
    frame_ancestors: &[O],
    shape: SchemeShape,
) -> String {
    let cdns = cdn_sources(cdn_hosts);
    let mut ancestors: Vec<&str> = Vec::new();
    for origin in frame_ancestors {
        let origin = origin.as_ref();
        if is_valid_frame_ancestor(origin) && !ancestors.contains(&origin) {
            ancestors.push(origin);
        }
    }
    if ancestors.is_empty() {
        ancestors.push("'none'");
    }
    let mut directives = fetch_directives(&cdns, Some(shape.kit_url()));
    directives.push(format!("frame-ancestors {}", ancestors.join(" ")));
    directives.push(format!("sandbox {SANDBOX}"));
    directives.join("; ")
}

/// The policy for a `<meta http-equiv="Content-Security-Policy">` tag in an
/// exported file (D10): the header policy minus `frame-ancestors` and
/// `sandbox`, which browsers ignore in a meta tag, and minus the kit's
/// `script-src` source: an export inlines the kit, and outside the app the
/// scheme does not resolve.
pub fn meta_policy<S: AsRef<str>>(cdn_hosts: &[S]) -> String {
    fetch_directives(&cdn_sources(cdn_hosts), None).join("; ")
}

/// The security headers every `claudette-doc://` response carries, given its
/// policy. Content-Type is set by the caller.
pub fn security_headers(policy: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Content-Security-Policy", policy.to_string()),
        ("X-Content-Type-Options", "nosniff".to_string()),
        ("Referrer-Policy", "no-referrer".to_string()),
        ("Cache-Control", "private, no-store".to_string()),
        ("Permissions-Policy", PERMISSIONS_POLICY.to_string()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::documents::settings::DEFAULT_CDN_ALLOWLIST;

    const APP_ORIGINS: [&str; 2] = ["claudette-app://localhost", "http://localhost:14253"];
    const MAC: SchemeShape = SchemeShape::Custom;

    /// The header policy for the default allowlist before the block kit
    /// (rich blocks, #1219), byte for byte.
    const BEFORE_KIT: &str = "default-src 'none'; \
         script-src 'unsafe-inline' 'unsafe-eval' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; \
         style-src 'unsafe-inline' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.googleapis.com; \
         font-src data: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.gstatic.com; \
         img-src data: blob: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; \
         media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'; \
         frame-ancestors claudette-app://localhost http://localhost:14253; \
         sandbox allow-scripts allow-popups";

    /// `policy` as (directive name, sources) pairs.
    fn directives(policy: &str) -> Vec<(String, Vec<String>)> {
        policy
            .split("; ")
            .map(|d| {
                let mut words = d.split(' ').map(str::to_string);
                let name = words.next().unwrap();
                (name, words.collect())
            })
            .collect()
    }

    /// The kit adds exactly one source, to `script-src`, and nothing else
    /// moves: every other directive, the sandbox flags and the ancestors are
    /// byte-identical to the policy before the kit. Both URL shapes.
    #[test]
    fn the_kit_adds_exactly_one_script_source() {
        for (shape, token) in [
            (SchemeShape::Custom, "claudette-doc://kit/blocks.js"),
            (
                SchemeShape::WebView2,
                "http://claudette-doc.localhost/kit/blocks.js",
            ),
        ] {
            let before = directives(BEFORE_KIT);
            let after = directives(&header_policy(DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS, shape));
            assert_eq!(before.len(), after.len());
            for ((bn, bs), (an, a)) in before.iter().zip(&after) {
                assert_eq!(bn, an);
                if bn == "script-src" {
                    let mut without: Vec<String> = a.clone();
                    let at = without.iter().position(|s| s == token).expect("kit source");
                    without.remove(at);
                    assert_eq!(&without, bs, "{shape:?}");
                    assert_eq!(a.len(), bs.len() + 1);
                } else {
                    assert_eq!(a, bs, "{bn} changed for {shape:?}");
                }
            }
        }
    }

    #[test]
    fn kit_urls_per_shape() {
        assert_eq!(
            SchemeShape::Custom.kit_url(),
            "claudette-doc://kit/blocks.js"
        );
        assert_eq!(
            SchemeShape::WebView2.kit_url(),
            "http://claudette-doc.localhost/kit/blocks.js"
        );
        assert_eq!(
            SchemeShape::current(),
            if cfg!(windows) {
                SchemeShape::WebView2
            } else {
                SchemeShape::Custom
            }
        );
    }

    #[test]
    fn default_allowlist_policy_is_exact() {
        assert_eq!(
            header_policy(DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS, MAC),
            "default-src 'none'; \
             script-src 'unsafe-inline' 'unsafe-eval' claudette-doc://kit/blocks.js https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; \
             style-src 'unsafe-inline' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.googleapis.com; \
             font-src data: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.gstatic.com; \
             img-src data: blob: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; \
             media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'; \
             frame-ancestors claudette-app://localhost http://localhost:14253; \
             sandbox allow-scripts allow-popups"
        );
    }

    #[test]
    fn custom_allowlist_policy_is_exact() {
        assert_eq!(
            header_policy(&["esm.sh"], &["http://localhost:14253"], MAC),
            "default-src 'none'; \
             script-src 'unsafe-inline' 'unsafe-eval' claudette-doc://kit/blocks.js https://esm.sh; \
             style-src 'unsafe-inline' https://esm.sh https://fonts.googleapis.com; \
             font-src data: https://esm.sh https://fonts.gstatic.com; \
             img-src data: blob: https://esm.sh; \
             media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'; \
             frame-ancestors http://localhost:14253; \
             sandbox allow-scripts allow-popups"
        );
    }

    #[test]
    fn empty_allowlist_leaves_no_stray_spaces() {
        let policy = header_policy::<&str, &str>(&[], &APP_ORIGINS, MAC);
        assert!(
            policy.contains(
                "script-src 'unsafe-inline' 'unsafe-eval' claudette-doc://kit/blocks.js; "
            )
        );
        assert!(policy.contains("img-src data: blob:; "));
        assert!(!policy.contains("  "));
    }

    #[test]
    fn invalid_allowlist_entries_never_reach_the_header() {
        let hostile = [
            "evil.com; connect-src *",
            "*",
            "*.example.com",
            "https://example.com",
            "example.com:443",
            "example.com/path",
            "Example.com",
            "localhost",
            "example.c",
            "example.c0m",
            "exa mple.com",
            "'unsafe-hashes'",
            "",
            ".com",
            "data:",
            "example.com.",
            "cdn.example.com.",
            "exämple.com",
            "example.cöm",
            "xn--exmple-cua.com.",
        ];
        let policy = header_policy(&hostile, &APP_ORIGINS, MAC);
        assert_eq!(policy, header_policy::<&str, &str>(&[], &APP_ORIGINS, MAC));
        for host in hostile {
            assert!(!is_valid_host(host), "{host:?} should be rejected");
        }
        assert!(is_valid_host("cdn.example-1.co.uk"));
    }

    #[test]
    fn duplicate_hosts_appear_once() {
        let policy = header_policy(&["unpkg.com", "unpkg.com"], &APP_ORIGINS, MAC);
        assert_eq!(policy.matches("https://unpkg.com").count(), 4);
    }

    #[test]
    fn malformed_frame_ancestors_are_dropped_and_empty_means_none() {
        let policy = header_policy(
            DEFAULT_CDN_ALLOWLIST,
            &["*", "claudette-app://localhost; script-src *", "https:", ""],
            MAC,
        );
        assert!(policy.contains("frame-ancestors 'none'; "), "{policy}");
        let none = header_policy::<&str, &str>(&[], &[], MAC);
        assert!(none.contains("frame-ancestors 'none'; "));
    }

    #[test]
    fn network_and_sandbox_directives_are_always_closed() {
        let policy = header_policy(DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS, MAC);
        let directives: Vec<&str> = policy.split("; ").collect();
        assert!(directives.contains(&"default-src 'none'"));
        assert!(directives.contains(&"connect-src 'none'"));
        assert!(directives.contains(&"form-action 'none'"));
        assert!(directives.contains(&"base-uri 'none'"));
        assert!(directives.contains(&"webrtc 'block'"));
        assert!(directives.contains(&"sandbox allow-scripts allow-popups"));
        assert!(!policy.contains("allow-same-origin"));
        assert!(!policy.contains("allow-forms"));
    }

    #[test]
    fn meta_policy_drops_header_only_directives() {
        let meta = meta_policy(DEFAULT_CDN_ALLOWLIST);
        let header = header_policy(DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS, MAC);
        assert!(!meta.contains("frame-ancestors"));
        assert!(!meta.contains("sandbox"));
        // The export inlines the kit, so the meta policy has no kit source;
        // otherwise it is the header's prefix.
        assert!(!meta.contains("claudette-doc"));
        assert!(
            header
                .replace(" claudette-doc://kit/blocks.js", "")
                .starts_with(&meta)
        );
        assert!(meta.contains("connect-src 'none'"));
    }

    #[test]
    fn security_headers_are_exact() {
        assert_eq!(
            security_headers(NOT_FOUND_POLICY),
            vec![
                ("Content-Security-Policy", "default-src 'none'".to_string()),
                ("X-Content-Type-Options", "nosniff".to_string()),
                ("Referrer-Policy", "no-referrer".to_string()),
                ("Cache-Control", "private, no-store".to_string()),
                (
                    "Permissions-Policy",
                    "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()".to_string()
                ),
            ]
        );
    }
}
