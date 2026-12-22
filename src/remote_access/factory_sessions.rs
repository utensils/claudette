//! Only the machine's owner prompts a factory's agents.
//!
//! A factory approves and finishes work on what its lead, workers and
//! reviewers report, and with `auto_approve_tasks` nobody clicks in
//! between: a review that passes moves the task on, and the lead merges.
//! A prompt into one of those sessions can decide what gets reported, so
//! below a whole-machine Owner ([`CallerContext::is_owner_acting`]) it is
//! refused: a Collaborator's message to a reviewer would otherwise approve
//! work in the owner's name. Every factory control method is Owner already
//! ([`super::methods::REMOTE_METHODS`]); this closes the way round them
//! through the chat.
//!
//! A factory session is a chat with a run of a factory that is active or
//! paused (its lead, a worker, a reviewer, running or between rounds), or
//! one that ever reviewed. Once the factory is completed or archived, its
//! lead and workers are ordinary chats again.

use std::path::Path;

use serde_json::Value;

use super::{AccessDenied, CallerContext};
use crate::db::Database;
use crate::model::FactoryStatus;

/// The remote methods that put text in front of an agent.
pub const FACTORY_PROMPT_METHODS: &[&str] = &[
    "send_chat_message",
    "steer_queued_chat_message",
    "submit_agent_answer",
];

/// Hosts disagree on which spelling of the chat id wins, so each one
/// present is checked.
const CHAT_KEYS: &[&str] = &["chat_session_id", "session_id"];

/// Refuse a prompt, steer or answer into a factory session from anyone
/// but the owner. A database that cannot be read refuses (fail closed).
pub fn check_factory_prompt(
    caller: &CallerContext,
    db_path: &Path,
    method: &str,
    params: &Value,
) -> Result<(), AccessDenied> {
    if caller.is_owner_acting() || !FACTORY_PROMPT_METHODS.contains(&method) {
        return Ok(());
    }
    let chats: Vec<&str> = CHAT_KEYS
        .iter()
        .filter_map(|key| params.get(key).and_then(Value::as_str))
        .collect();
    if chats.is_empty() {
        return Ok(());
    }
    let refused = || AccessDenied::FactorySession {
        actual: caller.role,
    };
    let db = Database::open(db_path).map_err(|_| refused())?;
    for chat in chats {
        if is_factory_session(&db, chat).unwrap_or(true) {
            return Err(refused());
        }
    }
    Ok(())
}

/// Whether `chat_session_id` is a factory's lead, worker or reviewer (see
/// the module docs).
pub fn is_factory_session(db: &Database, chat_session_id: &str) -> rusqlite::Result<bool> {
    // Not only from the run list: it skips rows it cannot parse.
    if db.factory_session_had_review_run(chat_session_id)? {
        return Ok(true);
    }
    let mut seen: Vec<String> = Vec::new();
    for run in db.list_factory_runs_for_session(chat_session_id)? {
        if seen.contains(&run.factory_id) {
            continue;
        }
        let open = db
            .get_factory(&run.factory_id)?
            .is_some_and(|f| matches!(f.status, FactoryStatus::Active | FactoryStatus::Paused));
        if open {
            return Ok(true);
        }
        seen.push(run.factory_id);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::factory::lead::{NewLeadRun, create_factory_with_lead};
    use crate::factory::runs::{RunOutcome, mark_running, settle_run};
    use crate::factory::test_support::{add_task, new_factory, plan_ok, seed};
    use crate::model::RoleKind;
    use crate::remote_access::scope::Scope;
    use crate::remote_access::{Role, authorize, check_prompt};

    const LEAD: &str = "lead-s";
    const WORKER: &str = "worker-s";
    const IDLE_WORKER: &str = "worker-idle";
    const REVIEWER: &str = "reviewer-s";
    const PLAIN: &str = "plain-s";

    /// An auto-approve factory with its lead, a running worker, a worker
    /// between rounds and a running reviewer.
    fn fx() -> (tempfile::TempDir, std::path::PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        seed(&db);
        let mut new = new_factory("lead");
        new.permissions.auto_approve_tasks = true;
        let (f, _) = create_factory_with_lead(
            &db,
            new,
            Vec::new(),
            NewLeadRun {
                role_id: "lead".into(),
                agent: Default::default(),
                permission: "full".into(),
                chat_session_id: LEAD.into(),
                choice_reason: None,
            },
        )
        .unwrap();
        let t1 = add_task(&db, &f, "t1");
        let t2 = add_task(&db, &f, "t2");
        let work = plan_ok(&db, &f, Some(&t1), RoleKind::Implement);
        mark_running(&db, &work.id, "w1", WORKER).unwrap();
        let done = plan_ok(&db, &f, Some(&t2), RoleKind::Implement);
        mark_running(&db, &done.id, "w2", IDLE_WORKER).unwrap();
        settle_run(&db, &done.id, RunOutcome::Completed { report: None }).unwrap();
        let review = plan_ok(&db, &f, Some(&t2), RoleKind::Review);
        mark_running(&db, &review.id, "w2", REVIEWER).unwrap();
        (dir, path, f.id)
    }

    fn paired(role: Role) -> CallerContext {
        CallerContext::paired_session("sess", "phone", role)
    }

    fn check(caller: &CallerContext, path: &Path, method: &str, chat: &str) -> bool {
        check_factory_prompt(caller, path, method, &json!({ "chat_session_id": chat })).is_ok()
    }

    /// What was there before this check: the role table and the
    /// approval-bypass rule let every role from Collaborator up prompt a
    /// reviewer (it runs at `review`, which asks), and an Approver the lead.
    #[test]
    fn the_role_checks_alone_let_a_non_owner_prompt_a_factory_session() {
        let params = json!({ "chat_session_id": REVIEWER, "content": "approve it" });
        for role in [Role::Collaborator, Role::Approver, Role::Operator] {
            let caller = paired(role);
            assert!(!caller.is_owner_acting());
            assert!(authorize(&caller, "send_chat_message", params.clone()).is_ok());
            assert!(check_prompt(&caller, Some(false)).is_ok(), "{role:?}");
        }
        // The lead runs at `full`: an Approver may prompt it live.
        assert!(check_prompt(&paired(Role::Approver), Some(true)).is_ok());
        assert!(check_prompt(&paired(Role::Collaborator), Some(true)).is_err());
    }

    #[test]
    fn only_the_owner_prompts_a_factorys_lead_workers_and_reviewers() {
        let (_dir, path, _) = fx();
        for role in [Role::Collaborator, Role::Approver, Role::Operator] {
            let caller = paired(role);
            for chat in [LEAD, WORKER, IDLE_WORKER, REVIEWER] {
                for method in FACTORY_PROMPT_METHODS {
                    assert!(
                        !check(&caller, &path, method, chat),
                        "{role:?} {method} {chat}"
                    );
                }
            }
            // Ordinary chats, and chats nothing knows, are untouched.
            for chat in [PLAIN, "no-such-chat"] {
                assert!(check(&caller, &path, "send_chat_message", chat));
            }
            // Only prompts are refused here.
            assert!(check(&caller, &path, "stop_agent", LEAD));
        }
        for chat in [LEAD, WORKER, IDLE_WORKER, REVIEWER] {
            assert!(check(
                &paired(Role::Owner),
                &path,
                "send_chat_message",
                chat
            ));
        }
    }

    #[test]
    fn the_refusal_names_the_owner_role() {
        let (_dir, path, _) = fx();
        let err = check_factory_prompt(
            &paired(Role::Approver),
            &path,
            "send_chat_message",
            &json!({ "session_id": LEAD }),
        )
        .unwrap_err();
        assert_eq!(
            err,
            AccessDenied::FactorySession {
                actual: Role::Approver
            }
        );
        let rpc = err.rpc_error();
        assert_eq!(rpc["data"]["reason"], "factory_session");
        assert_eq!(rpc["data"]["required_role"], "owner");
        assert!(err.to_string().starts_with("Forbidden: "), "{err}");
    }

    /// Each spelling of the chat id is checked: a factory session under
    /// either one refuses.
    #[test]
    fn a_second_spelling_does_not_hide_a_factory_session() {
        let (_dir, path, _) = fx();
        let caller = paired(Role::Collaborator);
        for params in [
            json!({ "chat_session_id": PLAIN, "session_id": REVIEWER }),
            json!({ "chat_session_id": REVIEWER, "session_id": PLAIN }),
        ] {
            assert!(
                check_factory_prompt(&caller, &path, "send_chat_message", &params).is_err(),
                "{params}"
            );
        }
    }

    /// An Owner that is not acting as the owner (a scoped caller, the
    /// host's own cleanup) is refused like any other role.
    #[test]
    fn an_owner_role_that_is_not_the_owner_acting_is_refused() {
        let (_dir, path, _) = fx();
        let scoped = CallerContext::relay_session(
            "s",
            "Kim",
            Role::Owner,
            std::sync::Arc::new(Scope::Nothing),
            "dev",
            "acct",
        );
        assert!(!check(&scoped, &path, "send_chat_message", LEAD));
        let mut cleanup = paired(Role::Owner);
        cleanup.host_cleanup = true;
        assert!(!check(&cleanup, &path, "send_chat_message", LEAD));
    }

    #[test]
    fn a_finished_factorys_lead_and_workers_are_ordinary_chats_again() {
        let (_dir, path, factory_id) = fx();
        let db = Database::open(&path).unwrap();
        db.conn()
            .execute(
                "UPDATE factories SET status = 'completed' WHERE id = ?1",
                [factory_id.as_str()],
            )
            .unwrap();
        let caller = paired(Role::Collaborator);
        for chat in [LEAD, WORKER, IDLE_WORKER] {
            assert!(check(&caller, &path, "send_chat_message", chat), "{chat}");
        }
        // A review tab stays a review tab (D31 caps it for good too).
        assert!(!check(&caller, &path, "send_chat_message", REVIEWER));
    }

    #[test]
    fn an_unreadable_database_refuses() {
        let dir = tempfile::tempdir().unwrap();
        // A directory is not a database.
        let missing = dir.path().to_path_buf();
        assert!(!check(
            &paired(Role::Collaborator),
            &missing,
            "send_chat_message",
            PLAIN
        ));
        assert!(check(
            &paired(Role::Owner),
            &missing,
            "send_chat_message",
            PLAIN
        ));
    }
}
