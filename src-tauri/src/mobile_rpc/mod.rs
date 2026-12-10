//! Mobile-facing RPC methods on the desktop host ("Share this machine").
//!
//! [`crate::remote_host`] reaches this module through one guard arm for
//! every mobile method ([`capabilities::is_mobile_method`]), before its
//! fall-through to the CLI's IPC dispatch. The handshake is served here;
//! every other method is served by its feature area's file ([`inbox`],
//! [`changes`], [`usage`], [`factories`]), so work in one area edits only
//! its own file, never `remote_host.rs`, `ipc.rs` or another area. Shared
//! logic belongs in the `claudette` crate (`src/ops/`), so the headless
//! server's twin (`src-server/src/mobile/`) serves the same method the
//! same way.
//!
//! `capabilities` is also answered for the CLI by `ipc.rs`, from
//! [`capabilities_reply`], so both callers get one record. Methods, roles,
//! scopes and features are declared per area in
//! [`claudette::model::capabilities`], which also documents the handshake
//! contract and the checklist for adding a method.

use claudette::model::capabilities::{self, HostKind};
use claudette::rpc::Capabilities;
use serde_json::Value;
use tauri::AppHandle;

mod changes;
mod factories;
pub(crate) mod inbox;
mod usage;

/// Whether `method` is served here rather than by the host's own arms or
/// the IPC fall-through.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) fn handles(method: &str) -> bool {
    capabilities::is_mobile_method(method)
}

/// Serve one mobile method for a paired device. Only called for names
/// [`handles`] accepts, after the role check.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
pub(crate) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    match method {
        "capabilities" => {
            let mut reply =
                serde_json::to_value(capabilities_reply()).map_err(|e| e.to_string())?;
            // D14: a paired device cannot call `doc.*`, so it is not offered.
            crate::ipc_documents::hide_from_remote(&mut reply);
            Ok(reply)
        }
        other => areas(app, other, params)
            .await
            .unwrap_or_else(|| Err(format!("Unknown method: {other}"))),
    }
}

/// Ask each area in turn; `None` when no area on this host serves `method`.
#[cfg_attr(not(feature = "server"), allow(dead_code))]
async fn areas(app: &AppHandle, method: &str, params: &Value) -> Option<Result<Value, String>> {
    if let Some(result) = inbox::dispatch(app, method, params).await {
        return Some(result);
    }
    if let Some(result) = changes::dispatch(app, method, params).await {
        return Some(result);
    }
    if let Some(result) = usage::dispatch(app, method, params).await {
        return Some(result);
    }
    factories::dispatch(app, method, params).await
}

/// The desktop's `capabilities` record, for paired devices and the CLI.
/// The first four fields are exactly what this host returned before the
/// handshake existed (the CLI prints them); the rest are additive.
pub(crate) fn capabilities_reply() -> Capabilities {
    let methods = crate::ipc::capability_methods();
    let methods: Vec<&str> = methods.iter().map(String::as_str).collect();
    capabilities::reply(
        HostKind::Desktop,
        crate::ipc::PROTOCOL_NAME,
        crate::ipc::PROTOCOL_VERSION,
        env!("CARGO_PKG_VERSION"),
        &methods,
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
        let sorted = crate::ipc::capability_methods();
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
        // The caller's role is added by the remote transport (#1203); the
        // desktop's own record (and so the CLI's reply) never claims one.
        assert!(reply.get("role").is_none(), "{reply}");
    }

    /// Only mobile methods are taken from the IPC fall-through.
    #[test]
    fn only_mobile_methods_are_routed_here() {
        assert!(handles("capabilities"));
        assert!(!handles("load_initial_data"));
        assert!(!handles("send_chat_message"));
    }
}
