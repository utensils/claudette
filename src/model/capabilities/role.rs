//! The caller's role in the `capabilities` reply (#1203).
//!
//! A host's own record ([`super::reply`]) describes the host and is the
//! same for every caller (the CLI prints it). The remote transport adds
//! the caller's role to it, with [`for_caller`], after the call passed the
//! role check: the WSS request loop for paired devices and the relayed
//! session's request handler, which serve both the desktop host and the
//! headless server.
//!
//! **Advisory only.** The value lets a phone hide controls its role can't
//! use. It grants nothing: every method is still checked against the
//! caller's role on the host ([`crate::remote_access::authorize`]), and
//! nothing a client sends (its params included) changes what is written
//! here or what the host enforces.

use serde_json::{Value, json};

use super::CAPABILITIES;
use crate::remote_access::CallerContext;

/// The reply key.
pub const ROLE_FIELD: &str = "role";

/// `result` as `caller` receives it: for `capabilities`, the host's record
/// with `role` set to the role this call was checked with
/// (`caller.role`), replacing any `role` the host put there. Any other
/// method's result, or a result that is not an object, passes unchanged.
///
/// The value is only the role; a scoped caller's grant (which workspaces
/// and repositories) is never added.
pub fn for_caller(caller: &CallerContext, method: &str, mut result: Value) -> Value {
    if method == CAPABILITIES
        && let Some(record) = result.as_object_mut()
    {
        record.insert(ROLE_FIELD.to_string(), json!(caller.role.as_str()));
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::model::capabilities::{HostKind, reply};
    use crate::remote_access::Role;
    use crate::remote_access::scope::Scope;

    fn record() -> Value {
        serde_json::to_value(reply(HostKind::Desktop, "claudette-ipc", 1, "1.0.0", &[])).unwrap()
    }

    /// The host's record has no role; the caller's is added, whatever it
    /// is, and nothing else changes.
    #[test]
    fn the_reply_carries_the_callers_role_and_is_otherwise_unchanged() {
        let host = record();
        assert!(host.get(ROLE_FIELD).is_none(), "{host}");
        for role in Role::ALL {
            let caller = CallerContext::paired_session("s", "phone", role);
            let mut seen = for_caller(&caller, CAPABILITIES, host.clone());
            assert_eq!(seen[ROLE_FIELD], role.as_str());
            seen.as_object_mut().unwrap().remove(ROLE_FIELD);
            assert_eq!(seen, host);
        }
    }

    /// A `role` already in the result (a host bug, or a host claiming its
    /// owner's role) is replaced by the caller's.
    #[test]
    fn a_role_in_the_hosts_result_is_replaced() {
        let mut forged = record();
        forged[ROLE_FIELD] = json!("owner");
        let viewer = CallerContext::paired_session("s", "phone", Role::Viewer);
        assert_eq!(
            for_caller(&viewer, CAPABILITIES, forged)[ROLE_FIELD],
            "viewer"
        );
    }

    /// A scoped caller gets its role and nothing about its grant.
    #[test]
    fn a_scoped_caller_gets_only_its_role() {
        let caller = CallerContext::relay_session(
            "s",
            "Kim",
            Role::Viewer,
            Arc::new(Scope::Granted {
                workspaces: ["granted-ws-x".to_string()].into(),
                repositories: ["granted-repo-y".to_string()].into(),
            }),
            "dev",
            "acct",
        );
        let seen = for_caller(&caller, CAPABILITIES, record());
        let mut keys: Vec<&str> = seen
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "app_version",
                "features",
                "host_kind",
                "methods",
                "protocol",
                "remote_protocol",
                "role",
                "version"
            ]
        );
        assert!(!seen.to_string().contains("granted-"), "{seen}");
    }

    /// Only `capabilities` gets a role; other results, and a result that is
    /// not an object, pass unchanged.
    #[test]
    fn other_methods_and_non_objects_pass_unchanged() {
        let caller = CallerContext::paired_session("s", "phone", Role::Owner);
        let listing = json!({"workspaces": []});
        assert_eq!(
            for_caller(&caller, "load_initial_data", listing.clone()),
            listing
        );
        assert_eq!(for_caller(&caller, CAPABILITIES, json!(null)), json!(null));
    }
}
