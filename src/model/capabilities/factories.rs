//! Factories (A4): software factories over the desktop's `factory_*` methods.
//!
//! This area's mobile methods and feature strings. Only this area's work
//! edits this file; see the parent module for the checklist.
//!
//! The phone reads and decides only, through the desktop's existing
//! `factory_*` methods, so this area declares **no methods**: the desktop
//! host answers every `factory_*` name in its factory branch before the
//! mobile arm (`remote_host.rs`, `dispatch_rpc`), with the same role and
//! scope rows as for any paired device (`remote_access::methods` and
//! `scope`). Declaring one here would route it to the mobile module, where
//! that branch would shadow it.
//!
//! What the phone's Factories tab calls (roles from `REMOTE_METHODS`; every
//! one is whole-machine only, so a person grant reaches none of them):
//!
//! | Board element | Method | Role |
//! |---|---|---|
//! | Factory list | `factory_portfolio` | Viewer |
//! | Lane counts, budget, decisions, runs | `factory_get_overview` | Viewer |
//! | A review loop's ask | `factory_task_review_rounds` | Viewer |
//! | Approve, or answer a lead's ask | `factory_owner_action_complete` | Owner |
//! | Answer a review loop's ask | `factory_review_loop_answer` | Owner |
//! | Refresh | event `factory-updated` `{factory_id}` | Viewer |
//!
//! [`FACTORIES`] promises that contract, `stage_counts` in the overview
//! included. A host advertises it only where the methods are served and
//! remote callers reach them, so the headless server (no factory
//! orchestrator) leaves it out.

use super::{Area, AreaFeature, Hosts};

/// The Factories tab: the methods in the table above, and
/// `FactoryOverview::stage_counts`.
pub const FACTORIES: &str = "factories";

/// The `factory_*` methods the Factories tab calls, as in the table above.
pub const CONTRACT_METHODS: &[&str] = &[
    "factory_portfolio",
    "factory_get_overview",
    "factory_task_review_rounds",
    "factory_owner_action_complete",
    "factory_review_loop_answer",
];

/// The decisions among [`CONTRACT_METHODS`]: they spend money and merge
/// code, so only an Owner of the whole machine makes them.
pub const DECISION_METHODS: &[&str] = &[
    "factory_owner_action_complete",
    "factory_review_loop_answer",
];

/// The board's refresh signal (`{factory_id}`).
pub const FACTORY_UPDATED_EVENT: &str = "factory-updated";

/// This area's declarations, collected through [`super::AREAS`].
pub const AREA: Area = Area {
    name: "factories",
    methods: &[],
    features: &[AreaFeature {
        name: FACTORIES,
        hosts: Hosts::DesktopOnly,
    }],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::capabilities::is_mobile_method;
    use crate::remote_access::events::required_role as event_role;
    use crate::remote_access::methods::required_role;
    use crate::remote_access::scope::{
        EventScope, MethodScope, Scope, ScopeEnv, check_call, event_scope, method_scope,
    };
    use crate::remote_access::{CallerContext, Role, authorize};
    use serde_json::json;

    fn caller(role: Role) -> CallerContext {
        CallerContext::paired_session("s", "phone", role)
    }

    /// Reads are open to every role on the whole machine; the board's
    /// decisions only to an Owner.
    #[test]
    fn the_board_is_viewer_and_its_decisions_are_owner_only() {
        for m in CONTRACT_METHODS {
            let expected = if DECISION_METHODS.contains(m) {
                Role::Owner
            } else {
                Role::Viewer
            };
            assert_eq!(required_role(m), Some(expected), "{m}");
            assert_eq!(method_scope(m), Some(MethodScope::MachineOnly), "{m}");
        }
        assert_eq!(event_role(FACTORY_UPDATED_EVENT), Role::Viewer);
    }

    /// Below Owner, a decision is refused before it reaches the host; an
    /// Owner's passes. Through `authorize`, the gate every remote call
    /// passes.
    #[test]
    fn a_decision_from_below_owner_is_refused() {
        let params = json!({"factory_id": "f", "action_id": 1, "task_id": "t", "answer": "accept"});
        for m in DECISION_METHODS {
            for role in [
                Role::Viewer,
                Role::Collaborator,
                Role::Approver,
                Role::Operator,
            ] {
                let refused = authorize(&caller(role), m, params.clone()).unwrap_err();
                assert!(
                    refused.to_string().starts_with("Forbidden: "),
                    "{m} {role}: {refused}"
                );
            }
            assert!(
                authorize(&caller(Role::Owner), m, params.clone()).is_ok(),
                "{m}"
            );
        }
    }

    /// A person granted a workspace or a repository reaches nothing of
    /// factories, as an Owner of their grant, and gets no refresh event.
    #[test]
    fn a_scoped_grant_sees_nothing_of_factories() {
        let db = crate::db::Database::open_in_memory().unwrap();
        let env = ScopeEnv {
            db: &db,
            owns_pty: &|_| false,
        };
        let granted = Scope::Granted {
            workspaces: ["w1".to_string()].into(),
            repositories: ["r1".to_string()].into(),
        };
        let mut params = json!({"factory_id": "f", "workspace_id": "w1", "repository_id": "r1"});
        for m in CONTRACT_METHODS {
            assert!(check_call(&granted, &env, m, &mut params).is_err(), "{m}");
            assert!(
                check_call(&Scope::Machine, &env, m, &mut params).is_ok(),
                "{m}"
            );
        }
        assert_eq!(
            event_scope(FACTORY_UPDATED_EVENT),
            Some(EventScope::MachineOnly)
        );
    }

    /// The area claims none of the methods it relies on: they stay with the
    /// desktop's factory branch, which runs before the mobile arm.
    #[test]
    fn the_area_routes_no_factory_method_to_the_mobile_module() {
        assert!(AREA.methods.is_empty());
        for m in CONTRACT_METHODS {
            assert!(!is_mobile_method(m), "{m}");
        }
    }
}
