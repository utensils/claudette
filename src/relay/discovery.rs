//! The capability handshake (`relay/PROTOCOL.md` §3):
//! `GET /.well-known/claudette-relay`, version selection and feature
//! flags.

use std::collections::HashMap;

use serde::Deserialize;

use super::encoding::RelayOrigin;
use super::error::RelayError;
use super::mailbox::PHASE3_MAX_ORIGIN_LEN;

/// Protocol versions this client speaks, ascending.
pub const SUPPORTED_VERSIONS: &[u32] = &[1];

/// The discovery path.
pub const DISCOVERY_PATH: &str = "/.well-known/claudette-relay";

/// Feature flags (§3.2). A flag the relay omits, or sends as anything but
/// `true`, is off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct Features {
    pub pipe: bool,
    pub direct_wss: bool,
    pub iroh: bool,
    pub push: bool,
    pub teams: bool,
    pub oidc: bool,
    pub invite_codes: bool,
    /// Public pages and private links (§22). Off by default; see
    /// [`Discovery::pages_content_origin`] for when it counts as on.
    pub pages: bool,
}

/// Limits (§3.1, §15). Missing keys take the documented defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Limits {
    pub pipe_max_bytes: u64,
    pub pipe_max_seconds: u64,
    /// Fixed at 65535 whatever the relay says.
    pub pipe_frame_max_bytes: u64,
    pub account_daily_pipe_bytes: u64,
    /// Largest page content, HTML or link blob (§22.7). Never above the
    /// protocol's 8 MiB, whatever the relay says.
    pub page_max_bytes: u64,
    /// Longest page expiry after the operation (§22.7). Never above 30
    /// days.
    pub page_max_expiry_seconds: u64,
    pub account_live_pages: u64,
    pub account_page_bytes: u64,
}

/// The protocol's `page_max_bytes` (§22.7).
pub const PAGE_MAX_BYTES: u64 = 8_388_608;
/// The protocol's `page_max_expiry_seconds`: 30 days (§22.7).
pub const PAGE_MAX_EXPIRY_SECONDS: u64 = 2_592_000;

impl Default for Limits {
    fn default() -> Self {
        Self {
            pipe_max_bytes: 1_073_741_824,
            pipe_max_seconds: 14_400,
            pipe_frame_max_bytes: 65_535,
            account_daily_pipe_bytes: 10_737_418_240,
            page_max_bytes: PAGE_MAX_BYTES,
            page_max_expiry_seconds: PAGE_MAX_EXPIRY_SECONDS,
            account_live_pages: 100,
            account_page_bytes: 268_435_456,
        }
    }
}

/// A validated discovery document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Discovery {
    /// The version this client will use: the highest both sides support.
    pub version: u32,
    pub relay_versions: Vec<u32>,
    /// Informational only.
    pub server_version: Option<String>,
    pub features: Features,
    pub limits: Limits,
    /// `oidc.display_name`, for the "Sign in with ..." button.
    pub oidc_display_name: Option<String>,
    /// `pages.content_origin` as sent (§22.2), unchecked. Use
    /// [`Discovery::pages_content_origin`], which validates it against
    /// the relay's origin.
    pub pages_content_origin: Option<String>,
}

#[derive(Deserialize)]
struct Wire {
    protocol: String,
    versions: Vec<u32>,
    #[serde(default)]
    server_version: Option<String>,
    #[serde(default)]
    features: HashMap<String, serde_json::Value>,
    #[serde(default)]
    limits: HashMap<String, serde_json::Value>,
    #[serde(default)]
    oidc: Option<WireOidc>,
    #[serde(default)]
    pages: Option<WirePages>,
}

#[derive(Deserialize)]
struct WirePages {
    #[serde(default)]
    content_origin: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct WireOidc {
    #[serde(default)]
    display_name: Option<String>,
}

/// The highest version in both `relay` and [`SUPPORTED_VERSIONS`].
pub fn select_version(relay: &[u32]) -> Option<u32> {
    SUPPORTED_VERSIONS
        .iter()
        .rev()
        .find(|v| relay.contains(v))
        .copied()
}

impl Discovery {
    /// Parse and validate a discovery document body.
    pub fn parse(body: &[u8]) -> Result<Self, RelayError> {
        let wire: Wire = serde_json::from_slice(body)
            .map_err(|e| RelayError::Discovery(format!("not a discovery document: {e}")))?;
        if wire.protocol != "claudette-relay" {
            return Err(RelayError::Discovery(format!(
                "not a Claudette relay (protocol {:?})",
                wire.protocol
            )));
        }
        let version = select_version(&wire.versions).ok_or_else(|| RelayError::Incompatible {
            relay_versions: wire.versions.clone(),
        })?;
        let flag = |k: &str| wire.features.get(k).and_then(|v| v.as_bool()) == Some(true);
        let features = Features {
            pipe: flag("pipe"),
            direct_wss: flag("direct_wss"),
            iroh: flag("iroh"),
            push: flag("push"),
            teams: flag("teams"),
            oidc: flag("oidc"),
            invite_codes: flag("invite_codes"),
            pages: flag("pages"),
        };
        let defaults = Limits::default();
        let limit = |k: &str, d: u64| wire.limits.get(k).and_then(|v| v.as_u64()).unwrap_or(d);
        let limits = Limits {
            pipe_max_bytes: limit("pipe_max_bytes", defaults.pipe_max_bytes),
            pipe_max_seconds: limit("pipe_max_seconds", defaults.pipe_max_seconds),
            pipe_frame_max_bytes: defaults.pipe_frame_max_bytes,
            account_daily_pipe_bytes: limit(
                "account_daily_pipe_bytes",
                defaults.account_daily_pipe_bytes,
            ),
            // An operator may lower these, never raise them (§22.7).
            page_max_bytes: limit("page_max_bytes", defaults.page_max_bytes).min(PAGE_MAX_BYTES),
            page_max_expiry_seconds: limit(
                "page_max_expiry_seconds",
                defaults.page_max_expiry_seconds,
            )
            .min(PAGE_MAX_EXPIRY_SECONDS),
            account_live_pages: limit("account_live_pages", defaults.account_live_pages),
            account_page_bytes: limit("account_page_bytes", defaults.account_page_bytes),
        };
        Ok(Self {
            version,
            relay_versions: wire.versions,
            server_version: wire.server_version,
            features,
            limits,
            oidc_display_name: wire.oidc.and_then(|o| o.display_name),
            pages_content_origin: wire
                .pages
                .and_then(|p| p.content_origin)
                .and_then(|v| v.as_str().map(str::to_string)),
        })
    }

    /// The content host's origin when pages are on and usable from
    /// `relay` (§3.2, §22.2): the flag is on, and `pages.content_origin`
    /// is a canonical origin (§2.4) of at most 255 bytes, `https` (plain
    /// `http` only on localhost), on another host than the relay. The
    /// relay origin itself must fit in a phase 3 layout (255 bytes, §2.2).
    /// `None` means the app hides pages.
    pub fn pages_content_origin(&self, relay: &RelayOrigin) -> Option<RelayOrigin> {
        if !self.features.pages || relay.as_str().len() > PHASE3_MAX_ORIGIN_LEN {
            return None;
        }
        let raw = self.pages_content_origin.as_deref()?;
        if raw.len() > PHASE3_MAX_ORIGIN_LEN {
            return None;
        }
        let origin = RelayOrigin::parse(raw).ok()?;
        // Canonical as sent, not merely parseable.
        if origin.as_str() != raw || origin.as_str().len() > PHASE3_MAX_ORIGIN_LEN {
            return None;
        }
        let host = |o: &RelayOrigin| {
            url::Url::parse(o.as_str())
                .ok()
                .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        };
        match (host(&origin), host(relay)) {
            (Some(content), Some(relay)) if content != relay => Some(origin),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"{
      "protocol": "claudette-relay", "versions": [1], "server_version": "0.1.0",
      "features": {"pipe": true, "direct_wss": true, "iroh": false, "push": false,
                   "teams": false, "oidc": true, "invite_codes": true, "future": true},
      "limits": {"pipe_max_bytes": 1073741824, "pipe_max_seconds": 14400,
                 "pipe_frame_max_bytes": 65535, "account_daily_pipe_bytes": 10737418240},
      "oidc": {"display_name": "Acme SSO"}, "unknown_top_level": {}
    }"#;

    #[test]
    fn parses_the_documented_example() {
        let d = Discovery::parse(DOC.as_bytes()).unwrap();
        assert_eq!(d.version, 1);
        assert!(d.features.pipe && d.features.oidc && d.features.invite_codes);
        assert!(!d.features.teams && !d.features.iroh);
        assert_eq!(d.limits, Limits::default());
        assert_eq!(d.oidc_display_name.as_deref(), Some("Acme SSO"));
    }

    #[test]
    fn refuses_another_protocol() {
        let doc = DOC.replace("\"claudette-relay\"", "\"other\"");
        assert!(matches!(
            Discovery::parse(doc.as_bytes()),
            Err(RelayError::Discovery(_))
        ));
    }

    #[test]
    fn refuses_unsupported_versions() {
        let doc = DOC.replace("\"versions\": [1]", "\"versions\": [2, 3]");
        assert_eq!(
            Discovery::parse(doc.as_bytes()),
            Err(RelayError::Incompatible {
                relay_versions: vec![2, 3]
            })
        );
    }

    fn pages_doc(content_origin: &str) -> String {
        format!(
            r#"{{"protocol":"claudette-relay","versions":[1],
                "features":{{"pages":true}},
                "limits":{{"page_max_bytes":99999999999,"page_max_expiry_seconds":99999999,
                           "account_live_pages":3}},
                "pages":{{"content_origin":"{content_origin}"}}}}"#
        )
    }

    #[test]
    fn pages_need_a_valid_content_origin_on_another_host() {
        let relay = RelayOrigin::parse("https://relay.example.com").unwrap();
        let d = Discovery::parse(pages_doc("https://pages.example.net").as_bytes()).unwrap();
        assert!(d.features.pages);
        assert_eq!(
            d.pages_content_origin(&relay).unwrap().as_str(),
            "https://pages.example.net"
        );
        // Operators may lower limits, never raise them past the protocol's.
        assert_eq!(d.limits.page_max_bytes, PAGE_MAX_BYTES);
        assert_eq!(d.limits.page_max_expiry_seconds, PAGE_MAX_EXPIRY_SECONDS);
        assert_eq!(d.limits.account_live_pages, 3);

        let long = format!("https://{}.example.net", "a".repeat(240));
        for bad in [
            "https://relay.example.com",      // the relay's own host
            "https://relay.example.com:8443", // same host, other port
            "http://pages.example.net",       // plain http off localhost
            "https://pages.example.net/",     // not canonical
            "https://Pages.example.net",      // not canonical
            "https://pages.example.net/x",    // a path
            long.as_str(),                    // over 255 bytes
            "not a url",
        ] {
            let d = Discovery::parse(pages_doc(bad).as_bytes()).unwrap();
            assert!(d.pages_content_origin(&relay).is_none(), "{bad}");
        }
        // Flag off, or no origin at all.
        let off = r#"{"protocol":"claudette-relay","versions":[1],
                      "pages":{"content_origin":"https://pages.example.net"}}"#;
        let d = Discovery::parse(off.as_bytes()).unwrap();
        assert!(!d.features.pages && d.pages_content_origin(&relay).is_none());
        let none = r#"{"protocol":"claudette-relay","versions":[1],"features":{"pages":true}}"#;
        let d = Discovery::parse(none.as_bytes()).unwrap();
        assert!(d.pages_content_origin(&relay).is_none());
        // Local development: http on localhost, the relay on 127.0.0.1.
        let local_relay = RelayOrigin::parse("http://127.0.0.1:4000").unwrap();
        let d = Discovery::parse(pages_doc("http://localhost:4001").as_bytes()).unwrap();
        assert!(d.pages_content_origin(&local_relay).is_some());
        // A relay origin too long for phase 3 layouts offers no pages.
        let long_relay =
            RelayOrigin::parse(&format!("https://{}.example.com", "r".repeat(250))).unwrap();
        let d = Discovery::parse(pages_doc("https://pages.example.net").as_bytes()).unwrap();
        assert!(d.pages_content_origin(&long_relay).is_none());
    }

    #[test]
    fn missing_or_non_boolean_flags_are_off_and_frame_cap_is_fixed() {
        let doc = r#"{"protocol":"claudette-relay","versions":[1,2],
                      "features":{"pipe":"yes"},"limits":{"pipe_frame_max_bytes":1}}"#;
        let d = Discovery::parse(doc.as_bytes()).unwrap();
        assert_eq!(d.version, 1);
        assert_eq!(d.features, Features::default());
        assert_eq!(d.limits.pipe_frame_max_bytes, 65_535);
    }
}
