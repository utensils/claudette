//! Usage (A3): usage summary, plan limits, the model list and photo attachments.
//! Workspace churn is served by the changes area (A2).
//!
//! This area's mobile methods and feature strings. Only this area's work
//! edits this file; see the parent module for the checklist.
//!
//! Who may see what:
//! - Spend, tokens and plan limits are account-wide, so `get_usage_summary`
//!   and `get_plan_limits` are Owner and whole-machine only, like every
//!   other machine-wide read (`get_app_setting`). A person granted one
//!   workspace never learns the account's spend.
//! - `list_models` returns backend and model names only (never URLs,
//!   commands or secret state), which any caller who may start a chat
//!   needs: Collaborator, and no host data for scope purposes.
//! - `send_chat_photos` is `send_chat_message` with photos: Collaborator,
//!   and the chat must be in scope.

use super::{Area, AreaFeature, Hosts, MobileMethod};
use crate::remote_access::Role;
use crate::remote_access::scope::MethodScope;

/// `get_usage_summary`: cost, sessions, success rate and tokens for today
/// and 30 days.
pub const USAGE_SUMMARY: &str = "usage_summary";
/// `get_plan_limits`: each provider's plan windows.
pub const PLAN_LIMITS: &str = "plan_limits";
/// `list_models`: backends and models a new chat can use.
pub const MODEL_LIST: &str = "model_list";
/// `send_chat_photos`: a prompt with photo attachments.
pub const PHOTO_ATTACHMENTS: &str = "photo_attachments";
/// `get_usage_summary`'s `by_model`: each window's cost split by model.
/// A field on the summary rather than a method, so the split and the
/// total come from one reply (one read of the database) and always agree.
pub const USAGE_BY_MODEL: &str = "usage_by_model";

/// This area's declarations, collected through [`super::AREAS`].
pub const AREA: Area = Area {
    name: "usage",
    methods: &[
        MobileMethod {
            name: "get_usage_summary",
            role: Role::Owner,
            scope: MethodScope::MachineOnly,
            hosts: Hosts::Both,
        },
        MobileMethod {
            name: "get_plan_limits",
            role: Role::Owner,
            scope: MethodScope::MachineOnly,
            hosts: Hosts::DesktopOnly,
        },
        MobileMethod {
            name: "list_models",
            role: Role::Collaborator,
            scope: MethodScope::NoHostData,
            hosts: Hosts::DesktopOnly,
        },
        MobileMethod {
            name: "send_chat_photos",
            role: Role::Collaborator,
            scope: MethodScope::Chat,
            hosts: Hosts::DesktopOnly,
        },
    ],
    features: &[
        AreaFeature {
            name: USAGE_SUMMARY,
            hosts: Hosts::Both,
        },
        AreaFeature {
            name: USAGE_BY_MODEL,
            hosts: Hosts::Both,
        },
        AreaFeature {
            name: PLAN_LIMITS,
            hosts: Hosts::DesktopOnly,
        },
        AreaFeature {
            name: MODEL_LIST,
            hosts: Hosts::DesktopOnly,
        },
        AreaFeature {
            name: PHOTO_ATTACHMENTS,
            hosts: Hosts::DesktopOnly,
        },
    ],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::capabilities::{HostKind, host_features};
    use crate::remote_access::methods::required_role;
    use crate::remote_access::scope::method_scope;

    /// Account-wide spend and limits: Owner, whole machine only.
    #[test]
    fn account_wide_usage_is_owner_and_machine_only() {
        for m in ["get_usage_summary", "get_plan_limits"] {
            assert_eq!(required_role(m), Some(Role::Owner), "{m}");
            assert_eq!(method_scope(m), Some(MethodScope::MachineOnly), "{m}");
        }
    }

    /// A person granted a workspace is refused account-wide usage, whatever
    /// their role; the whole machine is not.
    #[test]
    fn a_scoped_caller_never_gets_account_wide_usage() {
        use crate::remote_access::scope::{Scope, ScopeEnv, check_call};
        let db = crate::db::Database::open_in_memory().unwrap();
        let env = ScopeEnv {
            db: &db,
            owns_pty: &|_| false,
        };
        let granted = Scope::Granted {
            workspaces: ["w1".to_string()].into(),
            repositories: Default::default(),
        };
        for m in ["get_usage_summary", "get_plan_limits"] {
            let mut params = serde_json::json!({"workspace_id": "w1"});
            assert!(check_call(&granted, &env, m, &mut params).is_err(), "{m}");
            assert!(
                check_call(&Scope::Machine, &env, m, &mut params).is_ok(),
                "{m}"
            );
        }
    }

    #[test]
    fn photos_need_the_same_role_and_scope_as_sending() {
        assert_eq!(
            required_role("send_chat_photos"),
            required_role("send_chat_message")
        );
        assert_eq!(method_scope("send_chat_photos"), Some(MethodScope::Chat));
    }

    /// A Viewer can't list models (it can't start a chat); a Collaborator
    /// can. Checked through `authorize`, the gate every host call passes.
    #[test]
    fn a_viewer_is_refused_the_model_list() {
        use crate::remote_access::{CallerContext, authorize};
        let caller = |role| CallerContext::paired_session("s", "phone", role);
        assert!(authorize(&caller(Role::Viewer), "list_models", serde_json::json!({})).is_err());
        assert!(
            authorize(
                &caller(Role::Collaborator),
                "list_models",
                serde_json::json!({})
            )
            .is_ok()
        );
    }

    /// The headless server advertises only what it serves (D4). Cost by
    /// model is pure database, so both hosts serve it.
    #[test]
    fn the_server_leaves_out_desktop_only_features() {
        let server = host_features(HostKind::Server);
        assert!(server.contains(&USAGE_SUMMARY));
        assert!(server.contains(&USAGE_BY_MODEL));
        for f in [PLAN_LIMITS, MODEL_LIST, PHOTO_ATTACHMENTS] {
            assert!(!server.contains(&f), "{f}");
        }
        let desktop = host_features(HostKind::Desktop);
        assert!(desktop.contains(&PHOTO_ATTACHMENTS));
        assert!(desktop.contains(&USAGE_BY_MODEL));
    }
}
