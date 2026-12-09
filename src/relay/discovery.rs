//! The capability handshake (`relay/PROTOCOL.md` §3):
//! `GET /.well-known/claudette-relay`, version selection and feature
//! flags.

use std::collections::HashMap;

use serde::Deserialize;

use super::error::RelayError;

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
}

/// Limits (§3.1, §15). Missing keys take the documented defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Limits {
    pub pipe_max_bytes: u64,
    pub pipe_max_seconds: u64,
    /// Fixed at 65535 whatever the relay says.
    pub pipe_frame_max_bytes: u64,
    pub account_daily_pipe_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            pipe_max_bytes: 1_073_741_824,
            pipe_max_seconds: 14_400,
            pipe_frame_max_bytes: 65_535,
            account_daily_pipe_bytes: 10_737_418_240,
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
        };
        Ok(Self {
            version,
            relay_versions: wire.versions,
            server_version: wire.server_version,
            features,
            limits,
            oidc_display_name: wire.oidc.and_then(|o| o.display_name),
        })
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
