//! Decisions about a hosted turn's `agent_sessions` row that `send.rs`
//! makes while it holds the `agents` lock: closing the row when a turn fails
//! on a limit, and keeping it in step with the canonical id `system init`
//! reports. Stop claims a turn by clearing `active_pid` under that same lock
//! (`lifecycle::take_stop_snapshot`), so both decisions check that the turn
//! still runs on their process before they touch the row.

use std::collections::HashMap;

use claudette::db::Database;
use claudette::model::EndReason;

use crate::state::AgentSessionState;

/// The session's persistent process is `pid`, i.e. the session has not been
/// reset, slept, archived or respawned onto another process.
fn owns_process(session: &AgentSessionState, pid: u32) -> bool {
    session
        .persistent_session
        .as_ref()
        .is_some_and(|ps| ps.pid() == pid)
}

/// Close the session's row when the turn running on `pid` fails on a usage,
/// rate or context limit. The session itself continues: the next dispatch
/// reopens the row, as after Stop. Returns the reason written.
pub(crate) fn end_session_on_limit_result(
    session: Option<&AgentSessionState>,
    pid: u32,
    subtype: &str,
    is_error: Option<bool>,
    result: Option<&str>,
    db: &Database,
) -> Option<EndReason> {
    let reason = EndReason::for_turn_result(subtype, is_error, result)?;
    let session = session?;
    if session.active_pid != Some(pid) || session.session_id.is_empty() {
        return None;
    }
    db.end_agent_session(&session.session_id, reason).ok()?;
    Some(reason)
}

/// What a pre-init exit did to the chat's session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreInitExit {
    /// The turn still ran on the process: agent and resume state cleared,
    /// row closed as `error`.
    Failed,
    /// Stop had claimed the turn: agent and resume state cleared as for a
    /// failed start, but no reason written (Stop's halt writes `stopped`).
    StoppedBeforeInit,
    /// A newer turn or process owns the session, or there is none: nothing
    /// touched.
    Ignored,
}

/// Handle the exit of process `pid` before its turn reported `system init`.
///
/// The CLI never persisted the first-turn session id, so a `--resume` of it
/// would fail: the chat's agent entry and resume state are dropped so the
/// next attempt starts fresh. That holds whether the turn failed on its own
/// or Stop claimed it first (cleared `active_pid` under the same lock). Only
/// in the first case is the row closed here, as `error`; after Stop, Stop's
/// halt closes it as `stopped` from the id it snapshotted. A newer turn
/// (`active_pid` is another pid) or a respawned process owns the session
/// outright, and nothing is touched.
pub(crate) fn end_session_on_pre_init_exit(
    agents: &mut HashMap<String, AgentSessionState>,
    chat_session_id: &str,
    pid: u32,
    db: Option<&Database>,
) -> PreInitExit {
    let outcome = match agents.get(chat_session_id) {
        Some(session) if session.active_pid == Some(pid) => PreInitExit::Failed,
        Some(session)
            if session.active_pid.is_none()
                && session
                    .persistent_session
                    .as_ref()
                    .is_none_or(|ps| ps.pid() == pid) =>
        {
            PreInitExit::StoppedBeforeInit
        }
        _ => return PreInitExit::Ignored,
    };
    // The session is torn down here, so its usage launch context goes too.
    crate::commands::chat::send::turn_usage::forget([&chat_session_id.to_string()]);
    let ended_sid = match agents.get_mut(chat_session_id) {
        // Its commands are still being killed, and a missing session counts as
        // idle. Whoever kills them goes on with the entry; until then it is
        // as good as new.
        Some(session) if session.teardown.is_running() => {
            session.active_pid = None;
            session.turn_count = 0;
            super::background_stop::drop_process(session);
            let fresh = uuid::Uuid::new_v4().to_string();
            Some(std::mem::replace(&mut session.session_id, fresh))
        }
        _ => agents
            .remove(chat_session_id)
            .map(|session| session.session_id),
    };
    if let Some(db) = db {
        let _ = db.clear_chat_session_state(chat_session_id);
        if outcome == PreInitExit::Failed
            && let Some(sid) = ended_sid.as_deref().filter(|s| !s.is_empty())
        {
            let _ = db.end_agent_session(sid, EndReason::Error);
        }
    }
    outcome
}

/// Rows a `system init` touches.
pub(crate) struct InitIds<'a> {
    pub chat_session_id: &'a str,
    pub workspace_id: &'a str,
    pub repository_id: &'a str,
}

/// Adopt the canonical session id the CLI reports in `system init` and keep
/// its row in step. The id is adopted, and the chat's resume state saved,
/// whenever `pid` is still the session's process. The row is only
/// (re)opened while the turn still runs on `pid`: a Stop that claimed the
/// turn first has already closed it, and reopening it here would leave it
/// open with no turn left to close it.
pub(crate) fn reconcile_init_session(
    session: &mut AgentSessionState,
    pid: u32,
    canonical_sid: &str,
    ids: InitIds<'_>,
    db: Option<&Database>,
) {
    if !owns_process(session, pid) && session.active_pid != Some(pid) {
        return;
    }
    if session.session_id != canonical_sid {
        session.session_id = canonical_sid.to_string();
    }
    let turn_count = session.turn_count;
    let Some(db) = db.filter(|_| turn_count > 0) else {
        return;
    };
    let _ = db.save_chat_session_state(ids.chat_session_id, canonical_sid, turn_count);
    if session.active_pid != Some(pid) {
        return;
    }
    let _ = db.insert_agent_session(canonical_sid, ids.workspace_id, ids.repository_id);
    let _ = db.reopen_agent_session(canonical_sid);
    let _ = db.update_agent_session_turn(canonical_sid, turn_count);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use claudette::agent::{AgentSession, CodexAppServerSession, StreamEvent};
    use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};

    use super::*;

    const PID: u32 = 4242;

    fn fresh_session(session_id: &str, turn_count: u32, pid: Option<u32>) -> AgentSessionState {
        AgentSessionState {
            workspace_id: "w1".into(),
            session_id: session_id.to_string(),
            turn_count,
            active_pid: pid,
            custom_instructions: None,
            needs_attention: false,
            attention_kind: None,
            attention_notification_sent: false,
            persistent_session: None,
            claude_remote_control: crate::state::ClaudeRemoteControlStatus::disabled(),
            claude_remote_control_monitor_pid: None,
            local_user_message_uuids: Default::default(),
            mcp_config_dirty: false,
            session_plan_mode: false,
            session_allowed_tools: Vec::new(),
            session_fast_mode: false,
            session_disable_1m_context: false,
            session_backend_hash: String::new(),
            session_additional_dirs: Vec::new(),
            pending_permissions: Default::default(),
            running_background_tasks: Default::default(),
            background_wake_active: false,
            teardown: Default::default(),
            background_task_output_paths: Default::default(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    }

    fn seeded_db() -> Database {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: "/tmp/r1".into(),
            name: "r1".into(),
            path_slug: "r1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        db.insert_workspace(&Workspace {
            id: "w1".into(),
            repository_id: "r1".into(),
            name: "w1".into(),
            branch_name: "claudette/w1".into(),
            worktree_path: None,
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        })
        .unwrap();
        db
    }

    /// A session on persistent process `PID`, with a turn running on it
    /// when `turn_running`, and its row opened as a dispatch opens it.
    fn live_session(db: &Database, turn_running: bool) -> AgentSessionState {
        let mut session = fresh_session("sid-1", 1, turn_running.then_some(PID));
        session.persistent_session = Some(Arc::new(AgentSession::from_codex_app_server(
            CodexAppServerSession::new_for_test(PID),
        )));
        db.insert_agent_session("sid-1", "w1", "r1").unwrap();
        db.reopen_agent_session("sid-1").unwrap();
        session
    }

    fn row(db: &Database, sid: &str) -> (Option<String>, i64, Option<String>) {
        let (ended_at, ok, reason) = db.get_agent_session_end(sid).unwrap().unwrap();
        (ended_at, i64::from(ok), reason)
    }

    fn ids() -> InitIds<'static> {
        InitIds {
            chat_session_id: "chat-1",
            workspace_id: "w1",
            repository_id: "r1",
        }
    }

    // --- F1-1: limit results reported by Claude as success + is_error ---

    #[test]
    fn claude_limit_result_ends_running_turn_as_limit() {
        let db = seeded_db();
        let session = live_session(&db, true);
        let event: StreamEvent = serde_json::from_str(
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Prompt is too long"}"#,
        )
        .unwrap();
        let StreamEvent::Result {
            subtype,
            is_error,
            result,
            ..
        } = &event
        else {
            unreachable!()
        };
        assert_eq!(
            end_session_on_limit_result(
                Some(&session),
                PID,
                subtype,
                *is_error,
                result.as_deref(),
                &db
            ),
            Some(EndReason::Limit)
        );
        assert_eq!(row(&db, "sid-1").2.as_deref(), Some("limit"));
    }

    #[test]
    fn successful_result_or_unowned_turn_does_not_end_session() {
        let db = seeded_db();
        let session = live_session(&db, true);
        assert_eq!(
            end_session_on_limit_result(
                Some(&session),
                PID,
                "success",
                Some(false),
                Some("Added rate limit handling."),
                &db
            ),
            None
        );
        // Stop already claimed the turn: the limit belongs to Stop's end.
        let stopped = live_session(&db, false);
        assert_eq!(
            end_session_on_limit_result(
                Some(&stopped),
                PID,
                "success",
                Some(true),
                Some("Prompt is too long"),
                &db
            ),
            None
        );
        assert_eq!(row(&db, "sid-1").0, None);
    }

    // --- F1-2: Stop before the turn's `system init` ---

    #[test]
    fn init_after_stop_does_not_reopen_stopped_session() {
        let db = seeded_db();
        let mut session = live_session(&db, true);
        // Stop, exactly as `stop_agent` runs it: claim the turn under the
        // lock, then close the row.
        let (_, _, pid, ended_sid) =
            crate::commands::chat::lifecycle::take_stop_snapshot(&mut session);
        assert_eq!(pid, Some(PID));
        db.end_agent_session(ended_sid.as_deref().unwrap(), EndReason::Stopped)
            .unwrap();

        // The stopped turn's queued `system init` arrives afterwards.
        reconcile_init_session(&mut session, PID, "sid-1", ids(), Some(&db));

        let (ended_at, _, reason) = row(&db, "sid-1");
        assert!(ended_at.is_some(), "stopped session must stay closed");
        assert_eq!(reason.as_deref(), Some("stopped"));
        // Resume state is still adopted for the next `--resume`.
        assert_eq!(session.session_id, "sid-1");
    }

    #[test]
    fn init_after_stop_with_new_canonical_id_opens_no_row() {
        let db = seeded_db();
        let mut session = live_session(&db, true);
        crate::commands::chat::lifecycle::take_stop_snapshot(&mut session);
        db.end_agent_session("sid-1", EndReason::Stopped).unwrap();

        reconcile_init_session(&mut session, PID, "sid-canonical", ids(), Some(&db));

        assert_eq!(session.session_id, "sid-canonical");
        let rows = db.get_agent_session_end("sid-canonical").unwrap();
        assert_eq!(rows, None, "no open row for a turn Stop already ended");
    }

    #[test]
    fn init_on_a_running_turn_reopens_and_tracks_the_row() {
        let db = seeded_db();
        let mut session = live_session(&db, true);
        db.end_agent_session("sid-1", EndReason::Stopped).unwrap();

        reconcile_init_session(&mut session, PID, "sid-1", ids(), Some(&db));

        assert_eq!(row(&db, "sid-1"), (None, 0, None));
    }

    // --- Round 3: a process that exits before `system init` ---

    /// The chat row with resume state saved, and `agents` holding `session`.
    fn chat_with(
        db: &Database,
        session: AgentSessionState,
    ) -> (String, HashMap<String, AgentSessionState>) {
        let chat = db.create_chat_session("w1").unwrap();
        db.save_chat_session_state(&chat.id, &session.session_id, session.turn_count)
            .unwrap();
        let agents = HashMap::from([(chat.id.clone(), session)]);
        (chat.id, agents)
    }

    fn resume_state(db: &Database, chat_id: &str) -> (Option<String>, u32) {
        let chat = db.get_chat_session(chat_id).unwrap().unwrap();
        (chat.session_id, chat.turn_count)
    }

    #[test]
    fn pre_init_exit_of_running_turn_records_error_and_starts_fresh() {
        let db = seeded_db();
        let (chat_id, mut agents) = chat_with(&db, live_session(&db, true));

        assert_eq!(
            end_session_on_pre_init_exit(&mut agents, &chat_id, PID, Some(&db)),
            PreInitExit::Failed
        );

        assert_eq!(row(&db, "sid-1").2.as_deref(), Some("error"));
        assert!(!agents.contains_key(&chat_id), "next attempt starts fresh");
        assert_eq!(resume_state(&db, &chat_id), (None, 0));
    }

    /// Stop claims the turn, the process exits before `system init`, then
    /// Stop's halt finishes: the row ends `stopped`, and the chat starts
    /// fresh, because the CLI never persisted the first-turn id that a
    /// `--resume` would name.
    #[test]
    fn pre_init_exit_after_stop_records_stopped_and_starts_fresh() {
        let db = seeded_db();
        let (chat_id, mut agents) = chat_with(&db, live_session(&db, true));
        // Another chat in the workspace keeps its state.
        let mut other = fresh_session("sid-other", 3, Some(PID + 7));
        other.workspace_id = "w1".into();
        let other_chat = db.create_chat_session("w1").unwrap();
        db.save_chat_session_state(&other_chat.id, "sid-other", 3)
            .unwrap();
        agents.insert(other_chat.id.clone(), other);

        // Stop claims the turn under the lock, then kills the process...
        let (_, _, pid, ended_sid) =
            crate::commands::chat::lifecycle::take_stop_snapshot(agents.get_mut(&chat_id).unwrap());
        assert_eq!(pid, Some(PID));
        // ...whose exit reaches the stream before Stop's halt completes.
        assert_eq!(
            end_session_on_pre_init_exit(&mut agents, &chat_id, PID, Some(&db)),
            PreInitExit::StoppedBeforeInit
        );
        assert_eq!(row(&db, "sid-1"), (None, 0, None), "Stop owns the end");
        assert!(!agents.contains_key(&chat_id), "next dispatch starts fresh");
        assert_eq!(resume_state(&db, &chat_id), (None, 0));

        // Stop's halt then closes the row from its snapshot, and its
        // post-halt cleanup tolerates the removed entry.
        db.end_agent_session(ended_sid.as_deref().unwrap(), EndReason::Stopped)
            .unwrap();
        if let Some(session) = agents.get_mut(&chat_id) {
            session.forget_background_tasks();
        }
        assert_eq!(row(&db, "sid-1").2.as_deref(), Some("stopped"));

        // The other chat is untouched.
        assert_eq!(agents[&other_chat.id].session_id, "sid-other");
        assert_eq!(
            resume_state(&db, &other_chat.id),
            (Some("sid-other".into()), 3)
        );
    }

    /// The agent of an editing bot exits before its commands are gone. Without
    /// an entry the session would count as idle, and the workspace as free.
    #[test]
    fn pre_init_exit_during_a_teardown_keeps_a_fresh_entry() {
        for turn_running in [true, false] {
            let db = seeded_db();
            let (chat_id, mut agents) = chat_with(&db, live_session(&db, turn_running));
            let guard = agents[&chat_id].teardown.begin("w1");
            let outcome = end_session_on_pre_init_exit(&mut agents, &chat_id, PID, Some(&db));
            assert_ne!(outcome, PreInitExit::Ignored);
            let session = &agents[&chat_id];
            assert!(session.teardown.is_running());
            assert!(session.persistent_session.is_none() && session.active_pid.is_none());
            assert!(session.session_id != "sid-1" && session.turn_count == 0);
            assert_eq!(resume_state(&db, &chat_id), (None, 0));
            let reason = row(&db, "sid-1").2;
            assert_eq!(reason.as_deref(), turn_running.then_some("error"));
            drop(guard);
        }
    }

    #[test]
    fn pre_init_exit_after_stop_and_respawn_changes_nothing() {
        let db = seeded_db();
        let mut session = live_session(&db, false);
        // A newer dispatch already respawned the persistent process.
        session.persistent_session = Some(Arc::new(AgentSession::from_codex_app_server(
            CodexAppServerSession::new_for_test(PID + 1),
        )));
        let (chat_id, mut agents) = chat_with(&db, session);

        assert_eq!(
            end_session_on_pre_init_exit(&mut agents, &chat_id, PID, Some(&db)),
            PreInitExit::Ignored
        );
        assert!(agents.contains_key(&chat_id));
        assert_eq!(resume_state(&db, &chat_id), (Some("sid-1".into()), 1));
    }

    #[test]
    fn pre_init_exit_of_superseded_process_changes_nothing() {
        let db = seeded_db();
        let mut newer = live_session(&db, true);
        newer.active_pid = Some(PID + 1);
        let (chat_id, mut agents) = chat_with(&db, newer);

        assert_eq!(
            end_session_on_pre_init_exit(&mut agents, &chat_id, PID, Some(&db)),
            PreInitExit::Ignored
        );

        assert_eq!(row(&db, "sid-1"), (None, 0, None));
        assert_eq!(agents[&chat_id].active_pid, Some(PID + 1));
        assert_eq!(resume_state(&db, &chat_id), (Some("sid-1".into()), 1));
    }

    #[test]
    fn pre_init_exit_without_a_session_changes_nothing() {
        let db = seeded_db();
        let chat = db.create_chat_session("w1").unwrap();
        db.save_chat_session_state(&chat.id, "sid-x", 2).unwrap();
        let mut agents = HashMap::new();

        assert_eq!(
            end_session_on_pre_init_exit(&mut agents, &chat.id, PID, Some(&db)),
            PreInitExit::Ignored
        );
        assert_eq!(resume_state(&db, &chat.id), (Some("sid-x".into()), 2));
    }

    #[test]
    fn init_from_a_process_the_session_no_longer_uses_changes_nothing() {
        let db = seeded_db();
        let mut session = live_session(&db, true);
        reconcile_init_session(&mut session, PID + 1, "other", ids(), Some(&db));
        assert_eq!(session.session_id, "sid-1");
    }
}
