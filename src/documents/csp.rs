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
//! two cannot drift apart.

/// The iframe `sandbox` attribute and the CSP `sandbox` directive. Never add
/// `allow-same-origin` (it would give the document the parent's privileges if
/// the origins ever matched) or `allow-forms`.
pub const SANDBOX: &str = "allow-scripts allow-popups";

/// CDN hosts a document may load scripts, styles, fonts and images from when
/// the user has not configured an allowlist.
pub const DEFAULT_CDN_ALLOWLIST: [&str; 3] =
    ["cdn.jsdelivr.net", "cdnjs.cloudflare.com", "unpkg.com"];

/// The policy on every response that is not a document (404s, refusals).
pub const NOT_FOUND_POLICY: &str = "default-src 'none'";

/// Sent with every response so a document cannot ask for powerful features.
pub const PERMISSIONS_POLICY: &str =
    "camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()";

/// Whether `host` may appear in the CDN allowlist: `^[a-z0-9.-]+\.[a-z]{2,}$`.
///
/// Anything else (a scheme, a port, a path, a wildcard, whitespace, `;` or
/// `'`) would let an allowlist entry rewrite the policy, so it never reaches
/// the header.
pub fn is_valid_cdn_host(host: &str) -> bool {
    let Some((name, tld)) = host.rsplit_once('.') else {
        return false;
    };
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_lowercase())
}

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
        if is_valid_cdn_host(host) {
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

fn fetch_directives(cdns: &[String]) -> Vec<String> {
    vec![
        "default-src 'none'".to_string(),
        directive(
            "script-src",
            &["'unsafe-inline'", "'unsafe-eval'"],
            cdns,
            &[],
        ),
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
/// `cdn_hosts` is the allowlist; entries failing [`is_valid_cdn_host`] are
/// dropped. `frame_ancestors` are the app origins allowed to frame the
/// document; malformed entries are dropped, and an empty list becomes
/// `'none'`.
pub fn header_policy<S: AsRef<str>, O: AsRef<str>>(
    cdn_hosts: &[S],
    frame_ancestors: &[O],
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
    let mut directives = fetch_directives(&cdns);
    directives.push(format!("frame-ancestors {}", ancestors.join(" ")));
    directives.push(format!("sandbox {SANDBOX}"));
    directives.join("; ")
}

/// The policy for a `<meta http-equiv="Content-Security-Policy">` tag in an
/// exported file (D10): the header policy minus `frame-ancestors` and
/// `sandbox`, which browsers ignore in a meta tag.
pub fn meta_policy<S: AsRef<str>>(cdn_hosts: &[S]) -> String {
    fetch_directives(&cdn_sources(cdn_hosts)).join("; ")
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

    const APP_ORIGINS: [&str; 2] = ["tauri://localhost", "http://tauri.localhost"];

    #[test]
    fn default_allowlist_policy_is_exact() {
        assert_eq!(
            header_policy(&DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS),
            "default-src 'none'; \
             script-src 'unsafe-inline' 'unsafe-eval' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; \
             style-src 'unsafe-inline' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.googleapis.com; \
             font-src data: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com https://fonts.gstatic.com; \
             img-src data: blob: https://cdn.jsdelivr.net https://cdnjs.cloudflare.com https://unpkg.com; \
             media-src data: blob:; connect-src 'none'; form-action 'none'; base-uri 'none'; webrtc 'block'; \
             frame-ancestors tauri://localhost http://tauri.localhost; \
             sandbox allow-scripts allow-popups"
        );
    }

    #[test]
    fn custom_allowlist_policy_is_exact() {
        assert_eq!(
            header_policy(&["esm.sh"], &["http://localhost:14253"]),
            "default-src 'none'; \
             script-src 'unsafe-inline' 'unsafe-eval' https://esm.sh; \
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
        let policy = header_policy::<&str, &str>(&[], &APP_ORIGINS);
        assert!(policy.contains("script-src 'unsafe-inline' 'unsafe-eval'; "));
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
        let policy = header_policy(&hostile, &APP_ORIGINS);
        assert_eq!(policy, header_policy::<&str, &str>(&[], &APP_ORIGINS));
        for host in hostile {
            assert!(!is_valid_cdn_host(host), "{host:?} should be rejected");
        }
        assert!(is_valid_cdn_host("cdn.example-1.co.uk"));
    }

    #[test]
    fn duplicate_hosts_appear_once() {
        let policy = header_policy(&["unpkg.com", "unpkg.com"], &APP_ORIGINS);
        assert_eq!(policy.matches("https://unpkg.com").count(), 4);
    }

    #[test]
    fn malformed_frame_ancestors_are_dropped_and_empty_means_none() {
        let policy = header_policy(
            &DEFAULT_CDN_ALLOWLIST,
            &["*", "tauri://localhost; script-src *", "https:", ""],
        );
        assert!(policy.contains("frame-ancestors 'none'; "), "{policy}");
        let none = header_policy::<&str, &str>(&[], &[]);
        assert!(none.contains("frame-ancestors 'none'; "));
    }

    #[test]
    fn network_and_sandbox_directives_are_always_closed() {
        let policy = header_policy(&DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS);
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
        let meta = meta_policy(&DEFAULT_CDN_ALLOWLIST);
        let header = header_policy(&DEFAULT_CDN_ALLOWLIST, &APP_ORIGINS);
        assert!(!meta.contains("frame-ancestors"));
        assert!(!meta.contains("sandbox"));
        assert!(header.starts_with(&meta));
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
