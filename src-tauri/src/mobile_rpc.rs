//! Mobile-facing RPC methods on the desktop host ("Share this machine").
//!
//! [`crate::remote_host`] reaches this module through one guard arm for
//! every name in [`MOBILE_METHODS`], before its fall-through to the CLI's
//! IPC dispatch, so a new mobile method is added here (and to that list,
//! and to the remote role and scope tables) without editing
//! `remote_host.rs` or `ipc.rs`. Shared logic belongs in the `claudette`
//! crate (`src/ops/`), so the headless server's twin
//! (`src-server/src/mobile.rs`) serves the same method the same way.
//!
//! `capabilities` is also answered for the CLI by `ipc.rs`, from
//! [`capabilities_reply`], so both callers get one record. The handshake
//! contract, including how a client reads a host that predates it, is
//! documented in [`claudette::model::capabilities`].

use claudette::model::capabilities::{self, HostKind, MOBILE_METHODS};
use claudette::rpc::Capabilities;
use serde_json::Value;
use tauri::AppHandle;

/// Whether `method` is served here rather than by the host's own arms or
/// the IPC fall-through.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) fn handles(method: &str) -> bool {
    MOBILE_METHODS.contains(&method)
}

/// Serve one mobile method for a paired device. Only called for names
/// [`handles`] accepts, after the role check.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) async fn dispatch(
    _app: &AppHandle,
    method: &str,
    _params: &Value,
) -> Result<Value, String> {
    match method {
        "capabilities" => serde_json::to_value(capabilities_reply()).map_err(|e| e.to_string()),
        other => Err(format!("Unknown method: {other}")),
    }
}

/// The desktop's `capabilities` record, for paired devices and the CLI.
/// The first four fields are exactly what this host returned before the
/// handshake existed (the CLI prints them); the rest are additive.
pub(crate) fn capabilities_reply() -> Capabilities {
    capabilities::reply(
        HostKind::Desktop,
        crate::ipc::PROTOCOL_NAME,
        crate::ipc::PROTOCOL_VERSION,
        env!("CARGO_PKG_VERSION"),
        crate::ipc::METHODS,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The record a desktop returned before this change, pinned: every
    /// field and value is unchanged, and the new ones are added.
    #[test]
    fn the_reply_extends_the_legacy_record_without_changing_it() {
        let mut sorted: Vec<&str> = crate::ipc::METHODS.to_vec();
        sorted.sort();
        let legacy = json!({
            "protocol": "claudette-ipc",
            "version": 1,
            "app_version": env!("CARGO_PKG_VERSION"),
            "methods": sorted,
        });
        let reply = serde_json::to_value(capabilities_reply()).unwrap();
        for (key, value) in legacy.as_object().unwrap() {
            assert_eq!(&reply[key], value, "legacy field {key} changed");
        }
        assert_eq!(reply["host_kind"], "desktop");
        assert_eq!(reply["remote_protocol"], capabilities::REMOTE_PROTOCOL);
        assert_eq!(
            reply["features"],
            json!(capabilities::host_features(HostKind::Desktop))
        );
    }

    /// Only mobile methods are taken from the IPC fall-through.
    #[test]
    fn only_mobile_methods_are_routed_here() {
        assert!(handles("capabilities"));
        assert!(!handles("load_initial_data"));
        assert!(!handles("send_chat_message"));
    }
}
