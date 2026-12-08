//! When an `agent_sessions` row opens and closes around a process's life.
//!
//! Shared by every observer of an agent process: the hosted turn loop in
//! `send.rs`, self-started turns (`send/detached_turns.rs`) and the
//! per-process lifetime observer (`subagents::observe_process`), which is the
//! only one still listening while the process sits idle between turns.
//!
//! Every decision here reads `AgentSessionState` and writes the row while the
//! caller holds the `agents` lock. Stop claims a turn by clearing
//! `active_pid` under that same lock (`lifecycle::take_stop_snapshot`) before
//! it writes `stopped`, so a turn event is either handled before Stop claims
//! the turn, or sees the claim and leaves the row to Stop.

use tauri::{AppHandle, Manager};

use claudette::agent::{AgentEvent, StreamEvent};
use claudette::db::Database;
use claudette::model::EndReason;

use crate::state::{AgentSessionState, AppState};

/// Which observer saw a process exit. Exactly one of them records it, so a
/// hosted turn's own exit handling (in `send.rs`) is never raced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExitWitness {
    /// The owner of the turn running on the process: a self-started turn's
    /// recorder. Records only while that turn still holds `active_pid`.
    Turn,
    /// The process lifetime observer. Records only when no turn is running
    /// (`active_pid` is not this process): a running turn's owner records
    /// its own exit.
    Idle,
}

/// The session's persistent process is `pid`, i.e. the session has not been
/// reset, slept, archived or respawned onto another process.
fn owns_process(session: &AgentSessionState, pid: u32) -> bool {
    session
        .persistent_session
        .as_ref()
        .is_some_and(|ps| ps.pid() == pid)
}

/// Close the session's row when its persistent process exits. Returns the
/// reason written, or `None` when this witness does not own the exit.
pub(crate) fn end_session_on_process_exit(
    session: Option<&AgentSessionState>,
    pid: u32,
    exit_code: Option<i32>,
    witness: ExitWitness,
    db: &Database,
) -> Option<EndReason> {
    let session = session?;
    if session.session_id.is_empty() || !owns_process(session, pid) {
        return None;
    }
    let turn_running = session.active_pid == Some(pid);
    match witness {
        ExitWitness::Turn if !turn_running => return None,
        ExitWitness::Idle if turn_running => return None,
        _ => {}
    }
    let reason = EndReason::from_process_exit(exit_code);
    db.end_agent_session(&session.session_id, reason).ok()?;
    Some(reason)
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

/// Record a self-started turn's event that can end its session: a limit
/// `result`, or the process exiting mid-turn.
pub(crate) async fn record_turn_event(
    app: &AppHandle,
    chat_session_id: &str,
    pid: u32,
    event: &AgentEvent,
) {
    if !matches!(
        event,
        AgentEvent::ProcessExited(_) | AgentEvent::Stream(StreamEvent::Result { .. })
    ) {
        return;
    }
    let state = app.state::<AppState>();
    let agents = state.agents.read().await;
    let Ok(db) = Database::open(&state.db_path) else {
        return;
    };
    let session = agents.get(chat_session_id);
    match event {
        AgentEvent::ProcessExited(code) => {
            end_session_on_process_exit(session, pid, *code, ExitWitness::Turn, &db);
        }
        AgentEvent::Stream(StreamEvent::Result {
            subtype,
            is_error,
            result,
            ..
        }) => {
            end_session_on_limit_result(session, pid, subtype, *is_error, result.as_deref(), &db);
        }
        _ => {}
    }
}

/// Record a persistent process exiting while no turn runs on it.
pub(crate) async fn record_idle_exit(
    app: &AppHandle,
    chat_session_id: &str,
    pid: u32,
    exit_code: Option<i32>,
) {
    let state = app.state::<AppState>();
    let agents = state.agents.read().await;
    if let Ok(db) = Database::open(&state.db_path) {
        end_session_on_process_exit(
            agents.get(chat_session_id),
            pid,
            exit_code,
            ExitWitness::Idle,
            &db,
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use claudette::agent::{AgentSession, CodexAppServerSession};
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

    // --- F1-3: process exits during a self-started turn and while idle ---

    #[test]
    fn detached_turn_nonzero_exit_records_error() {
        let db = seeded_db();
        let session = live_session(&db, true);
        assert_eq!(
            end_session_on_process_exit(Some(&session), PID, Some(1), ExitWitness::Turn, &db),
            Some(EndReason::Error)
        );
        assert_eq!(row(&db, "sid-1").2.as_deref(), Some("error"));
        assert_eq!(row(&db, "sid-1").1, 0);
    }

    #[test]
    fn idle_process_exit_records_reason_from_exit_code() {
        for (code, reason) in [
            (Some(0), EndReason::Completed),
            (Some(137), EndReason::Error),
            (None, EndReason::Error),
        ] {
            let db = seeded_db();
            let session = live_session(&db, false);
            assert_eq!(
                end_session_on_process_exit(Some(&session), PID, code, ExitWitness::Idle, &db),
                Some(reason)
            );
            assert_eq!(row(&db, "sid-1").2.as_deref(), Some(reason.as_str()));
        }
    }

    #[test]
    fn each_exit_is_recorded_by_exactly_one_witness() {
        // Turn running: the idle observer must leave it to the turn's owner.
        let db = seeded_db();
        let session = live_session(&db, true);
        assert_eq!(
            end_session_on_process_exit(Some(&session), PID, Some(1), ExitWitness::Idle, &db),
            None
        );
        assert_eq!(row(&db, "sid-1").0, None);
        // Idle: a turn witness has no turn to speak for.
        let session = live_session(&db, false);
        assert_eq!(
            end_session_on_process_exit(Some(&session), PID, Some(1), ExitWitness::Turn, &db),
            None
        );
        assert_eq!(row(&db, "sid-1").0, None);
    }

    #[test]
    fn exit_of_a_process_the_session_no_longer_owns_is_ignored() {
        let db = seeded_db();
        // Respawned onto another process (or reset/slept: no session at all).
        let session = live_session(&db, false);
        for witness in [ExitWitness::Idle, ExitWitness::Turn] {
            assert_eq!(
                end_session_on_process_exit(Some(&session), PID + 1, Some(1), witness, &db),
                None
            );
            assert_eq!(
                end_session_on_process_exit(None, PID, Some(1), witness, &db),
                None
            );
        }
        assert_eq!(row(&db, "sid-1").0, None);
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

    #[test]
    fn init_from_a_process_the_session_no_longer_uses_changes_nothing() {
        let db = seeded_db();
        let mut session = live_session(&db, true);
        reconcile_init_session(&mut session, PID + 1, "other", ids(), Some(&db));
        assert_eq!(session.session_id, "sid-1");
    }
}
