use tauri::{AppHandle, Emitter, Manager, State};

use claudette::agent;
use claudette::db::Database;
use claudette::model::{ChatSession, EndReason};

use super::background_stop;
use crate::state::{AgentSessionState, AppState};

/// Event emitted whenever a chat session is archived so open windows and paired
/// remote clients drop the tab immediately instead of waiting for a workspace
/// reload.
pub(crate) const CHAT_SESSION_ARCHIVED_EVENT: &str = "chat-session-archived";

/// Overlay live runtime fields (agent_status, needs_attention, attention_kind)
/// from `AppState.agents` onto a `ChatSession` loaded from the DB. The DB
/// defaults are `Idle`/`false`/`None`; this replaces them with whatever the
/// running agent map reports.
fn hydrate_session(
    mut session: ChatSession,
    agents: &std::collections::HashMap<String, AgentSessionState>,
) -> ChatSession {
    if let Some(agent) = agents.get(&session.id) {
        session.agent_status = if agent.active_pid.is_some() {
            claudette::model::AgentStatus::Running
        } else if !agent.running_background_tasks.is_empty() {
            claudette::model::AgentStatus::IdleWithBackground
        } else {
            claudette::model::AgentStatus::Idle
        };
        session.needs_attention = agent.needs_attention;
        session.attention_kind = agent.attention_kind.map(|k| match k {
            crate::state::AttentionKind::Ask => claudette::model::AttentionKind::Ask,
            crate::state::AttentionKind::Plan => claudette::model::AttentionKind::Plan,
        });
    }
    session
}

#[tauri::command]
pub async fn list_chat_sessions(
    workspace_id: String,
    include_archived: Option<bool>,
    state: State<'_, AppState>,
) -> Result<Vec<ChatSession>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let sessions = db
        .list_chat_sessions_for_workspace(&workspace_id, include_archived.unwrap_or(false))
        .map_err(|e| e.to_string())?;
    let agents = state.agents.read().await;
    Ok(sessions
        .into_iter()
        .map(|s| hydrate_session(s, &agents))
        .collect())
}

#[tauri::command]
pub async fn get_chat_session(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<ChatSession, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let session = db
        .get_chat_session(&session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Session not found")?;
    let agents = state.agents.read().await;
    Ok(hydrate_session(session, &agents))
}

/// Body of [`create_chat_session`], extracted so unit tests can drive it
/// without going through Tauri's `State<'_, _>` plumbing. A brand-new chat
/// session has no entry in `state.agents`, so the live-agent overlay would
/// always be a no-op — we deliberately skip [`hydrate_session`] (and the
/// `state.agents` read it would require) so the "+ new session" click
/// can't get queued behind a streaming task that holds the agents lock
/// for writes per-event. The DB defaults (`Idle`, no attention) are
/// already the right values for a freshly-created session. See issue #574.
async fn create_chat_session_inner(
    state: &AppState,
    workspace_id: &str,
) -> Result<ChatSession, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.create_chat_session(workspace_id)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_chat_session(
    workspace_id: String,
    state: State<'_, AppState>,
) -> Result<ChatSession, String> {
    create_chat_session_inner(&state, &workspace_id).await
}

#[tauri::command]
pub async fn rename_chat_session(
    session_id: String,
    name: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let capped = claudette::model::validate_session_name(&name).map_err(String::from)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.rename_chat_session(&session_id, &capped)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_session_cli_invocation(
    state: State<'_, AppState>,
    chat_session_id: String,
    invocation: String,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.set_chat_session_cli_invocation(&chat_session_id, &invocation)
        .map_err(|e| e.to_string())
}

/// Reassign `sort_order` of chat sessions in the given workspace to match the
/// supplied id sequence. Used by the unified workspace-tab drag-reorder; for
/// files/diffs the order is volatile and only needs frontend state, so this
/// command only ever touches chat sessions.
#[tauri::command]
pub async fn reorder_chat_sessions(
    workspace_id: String,
    session_ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.reorder_chat_sessions(&workspace_id, &session_ids)
        .map_err(|e| e.to_string())
}

/// Restore an archived chat session — flips its status back to `active`
/// and clears `archived_at` so it reappears in the workspace's tab list.
/// Used by the workspace empty-tabs view's "resume previous session"
/// affordance. Returns the rehydrated session row.
#[tauri::command]
pub async fn restore_chat_session(
    session_id: String,
    state: State<'_, AppState>,
) -> Result<ChatSession, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let restored = db
        .restore_chat_session(&session_id)
        .map_err(|e| e.to_string())?;
    let agents = state.agents.read().await;
    Ok(hydrate_session(restored, &agents))
}

/// Record which chat session the user currently has focused in the frontend.
/// Background cleanup (such as auto-archiving resolved factory review rounds)
/// reads this so it never closes the tab under the user's cursor.
#[tauri::command]
pub async fn set_selected_chat_session(
    session_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut selected = state
        .selected_chat_session_id
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *selected = session_id;
    Ok(())
}

/// Stop and drop an idle agent process for `chat_session_id`, freeing its OS
/// subprocess and MCP bridge while keeping the tab open and its persisted
/// resume state intact. Returns `true` if a live idle entry was released,
/// `false` if none existed or the session is busy / waiting on a prompt /
/// running background work.
pub(crate) async fn release_idle_session_in(state: &AppState, chat_session_id: &str) -> bool {
    let removed = {
        let mut agents = state.agents.write().await;
        let is_idle = agents.get(chat_session_id).is_some_and(|s| {
            s.active_pid.is_none()
                && !s.needs_attention
                && s.pending_permissions.is_empty()
                && s.running_background_tasks.is_empty()
                && !s.background_wake_active
                && !s.teardown.is_running()
        });
        if !is_idle {
            return false;
        }
        crate::commands::chat::send::turn_usage::forget([&chat_session_id.to_string()]);
        agents.remove(chat_session_id)
    };
    let Some(removed) = removed else {
        return false;
    };
    state.drain_mcp_replies_for_session(chat_session_id).await;
    for pid in background_stop::agent_pids(&removed) {
        let _ = agent::stop_agent(pid).await;
    }
    if !removed.session_id.is_empty()
        && let Ok(db) = Database::open(&state.db_path)
    {
        let _ = db.end_agent_session(&removed.session_id, EndReason::Completed);
    }
    drop(removed);
    true
}

/// [`release_idle_session_in`] via `AppHandle`.
pub(crate) async fn release_idle_session(
    app: &AppHandle,
    chat_session_id: &str,
) -> Result<bool, String> {
    let state = app.state::<AppState>();
    Ok(release_idle_session_in(&state, chat_session_id).await)
}

/// Archive a chat session (soft-delete). Stops its running or idle agent
/// process first, then marks the row archived. By default — when the caller
/// omits `auto_replace` or passes `Some(true)` — closing the workspace's last
/// active session auto-creates a fresh `New chat` so every workspace stays at
/// ≥1 active session. Pass `Some(false)` to opt out: the workspace becomes
/// session-less and the frontend can surface its empty-tabs view. Returns the
/// newly created session when a replacement was made; `None` otherwise.
#[tauri::command]
pub async fn archive_chat_session(
    app: AppHandle,
    session_id: String,
    auto_replace: Option<bool>,
    state: State<'_, AppState>,
) -> Result<Option<ChatSession>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let session = db
        .get_chat_session(&session_id)
        .map_err(|e| e.to_string())?
        .ok_or("Session not found")?;
    let workspace_id = session.workspace_id.clone();
    crate::commands::workflow::on_session_closed(&app, &session_id).await;

    // A bot that reported can still run commands in the background.
    let ending = background_stop::Ending::Closed;
    background_stop::end_editing_bot(&app, &session_id, ending, |_| EndReason::Completed).await;

    // Stop and remove the live agent for this session — including an idle
    // persistent CLI (`persistent_session.pid()`), not just `active_pid`.
    // Keep `removed` alive across the async stop so the OS process cannot be
    // recycled before signalling and the MCP bridge drops cleanly afterwards.
    //
    // Intentionally do NOT delete the Pi session directory here — archive is
    // a reversible soft-delete (`restore_chat_session` keeps `session_id`),
    // so removing the on-disk transcript would leave a restored chat unable
    // to resume. Pi session-dir cleanup belongs in the reset / permanent
    // delete paths, not archive.
    let removed = {
        let mut agents = state.agents.write().await;
        crate::commands::chat::send::turn_usage::forget([&session_id]);
        agents.remove(&session_id)
    };
    if let Some(removed) = removed {
        state.drain_mcp_replies_for_session(&session_id).await;
        let mid_turn = removed.active_pid.is_some();
        for pid in background_stop::agent_pids(&removed) {
            let _ = agent::stop_agent(pid).await;
        }
        if !removed.session_id.is_empty() {
            let _ = db.end_agent_session(&removed.session_id, EndReason::for_sleep(mid_turn));
        }
        drop(removed);
    }

    let fresh = if auto_replace.unwrap_or(true) {
        db.archive_chat_session_ensuring_active(&session_id, &workspace_id)
            .map_err(|e| e.to_string())?
    } else {
        db.archive_chat_session_only(&session_id)
            .map_err(|e| e.to_string())?;
        None
    };

    let _ = app.emit(
        CHAT_SESSION_ARCHIVED_EVENT,
        serde_json::json!({
            "id": session_id,
            "workspace_id": workspace_id,
        }),
    );

    // Rebuild the tray so per-workspace running/attention aggregates reflect
    // the removed agent (and, if this was the last session, the auto-created
    // replacement). Without this, the tray can keep showing stale state until
    // another action triggers a rebuild.
    crate::tray::rebuild_tray(&app);

    if let Some(fresh) = fresh {
        let agents = state.agents.read().await;
        return Ok(Some(hydrate_session(fresh, &agents)));
    }

    Ok(None)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};
    use claudette::plugin_runtime::PluginRegistry;
    use std::path::PathBuf;
    use std::time::Duration;
    use tempfile::tempdir;

    pub(crate) fn make_repo(id: &str) -> Repository {
        Repository {
            id: id.into(),
            path: format!("/tmp/{id}"),
            name: id.into(),
            path_slug: id.into(),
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
        }
    }

    pub(crate) fn make_workspace(id: &str, repo_id: &str) -> Workspace {
        Workspace {
            id: id.into(),
            repository_id: repo_id.into(),
            name: id.into(),
            branch_name: format!("claudette/{id}"),
            worktree_path: None,
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        }
    }

    fn fresh_state(db_path: PathBuf) -> AppState {
        let plugins = PluginRegistry::discover(std::path::Path::new("/nonexistent"));
        AppState::new(db_path, std::path::PathBuf::from("/tmp"), plugins)
    }

    fn make_chat_session(id: &str) -> ChatSession {
        ChatSession {
            id: id.to_string(),
            workspace_id: "w1".to_string(),
            session_id: None,
            name: "New chat".to_string(),
            name_edited: false,
            turn_count: 0,
            sort_order: 0,
            status: claudette::model::SessionStatus::Active,
            created_at: String::new(),
            archived_at: None,
            cli_invocation: None,
            agent_status: AgentStatus::Idle,
            needs_attention: false,
            attention_kind: None,
        }
    }

    fn make_agent_state(background_tasks: &[&str], active_pid: Option<u32>) -> AgentSessionState {
        AgentSessionState {
            workspace_id: "w1".to_string(),
            session_id: "claude-session".to_string(),
            turn_count: 1,
            active_pid,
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
            running_background_tasks: background_tasks
                .iter()
                .map(|task| (*task).to_string())
                .collect(),
            background_wake_active: false,
            teardown: Default::default(),
            background_task_output_paths: std::collections::HashMap::new(),
            session_exited_plan: false,
            session_resolved_env: Default::default(),
            session_resolved_env_signature: String::new(),
            mcp_bridge: None,
            last_user_msg_id: None,
            posted_env_trust_warning: false,
            pending_history_prelude: None,
        }
    }

    /// Only a message this app did not write is taken for one typed on
    /// claude.ai, which has no author and so counts as the owner's.
    #[test]
    fn an_echo_is_known_as_a_prompt_a_steer_or_someone_elses() {
        use crate::state::EchoedMessage;
        let mut session = make_agent_state(&[], None);
        session.remember_local_user_message_uuid("prompt".into());
        session.remember_steer_uuid("steer".into(), "message-1".into());
        assert_eq!(session.take_echo("prompt"), EchoedMessage::Prompt);
        let message_id = "message-1".to_string();
        assert_eq!(
            session.take_echo("steer"),
            EchoedMessage::Steer { message_id }
        );
        for again in ["prompt", "steer", "typed on claude.ai"] {
            assert_eq!(session.take_echo(again), EchoedMessage::Elsewhere);
        }
    }

    /// A long session forgets its oldest echoes, never a steer it still waits
    /// for: an unknown one is saved as the owner's.
    #[test]
    fn a_pending_steer_outlives_the_cap_on_echoes() {
        use crate::state::EchoedMessage;
        let mut session = make_agent_state(&[], None);
        for i in 0..1023 {
            session.remember_local_user_message_uuid(format!("prompt-{i}"));
        }
        session.remember_steer_uuid("steer".into(), "message-1".into());
        for i in 0..5 {
            session.remember_local_user_message_uuid(format!("late-{i}"));
        }
        assert_eq!(session.local_user_message_uuids.len(), 1024);
        assert_eq!(session.take_echo("prompt-0"), EchoedMessage::Elsewhere);
        let message_id = "message-1".to_string();
        assert_eq!(
            session.take_echo("steer"),
            EchoedMessage::Steer { message_id }
        );
    }

    #[test]
    fn hydrate_session_reports_idle_with_background_when_tasks_are_running() {
        let mut agents = std::collections::HashMap::new();
        agents.insert("s1".to_string(), make_agent_state(&["task-1"], None));

        let session = hydrate_session(make_chat_session("s1"), &agents);

        assert_eq!(session.agent_status, AgentStatus::IdleWithBackground);
    }

    #[test]
    fn hydrate_session_reports_running_before_background_status() {
        let mut agents = std::collections::HashMap::new();
        agents.insert("s1".to_string(), make_agent_state(&["task-1"], Some(42)));

        let session = hydrate_session(make_chat_session("s1"), &agents);

        assert_eq!(session.agent_status, AgentStatus::Running);
    }

    /// Regression test for issue #574: while a streaming task holds
    /// `state.agents.write()`, clicking "+" must still create a session
    /// promptly. Tokio's RwLock is writer-preferring, so a `read().await`
    /// queued behind a writer (and behind further writers that re-queue)
    /// can starve indefinitely. The fix is for `create_chat_session` to
    /// not touch `state.agents` at all — a brand-new session has no entry
    /// to hydrate.
    #[tokio::test]
    async fn create_chat_session_does_not_block_on_agents_writer() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&make_repo("r1")).unwrap();
            db.insert_workspace(&make_workspace("w1", "r1")).unwrap();
        }

        let state = fresh_state(db_path);

        // Hold the agents write lock for the duration of the call —
        // simulates the streaming task in `send.rs` mid-turn.
        let writer = state.agents.write().await;

        // 500ms is generous: the create itself is microseconds. If we hit
        // the timeout, the call is blocked on `state.agents.read().await`.
        let outcome = tokio::time::timeout(
            Duration::from_millis(500),
            create_chat_session_inner(&state, "w1"),
        )
        .await;

        drop(writer);

        let session = outcome
            .expect(
                "create_chat_session blocked while another task held the agents write lock — \
                 issue #574 regression",
            )
            .expect("create_chat_session_inner returned an error");
        assert_eq!(session.workspace_id, "w1");
    }

    #[tokio::test]
    async fn release_idle_session_drops_idle_and_skips_busy_or_waiting() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&make_repo("r1")).unwrap();
            db.insert_workspace(&make_workspace("w1", "r1")).unwrap();
        }
        let state = fresh_state(db_path);
        {
            let mut agents = state.agents.write().await;
            agents.insert("idle".into(), make_agent_state(&[], None));
            agents.insert("busy".into(), make_agent_state(&[], Some(999_999)));
            agents.insert("bg".into(), make_agent_state(&["bg-1"], None));
            let mut attn = make_agent_state(&[], None);
            attn.needs_attention = true;
            agents.insert("attn".into(), attn);
        }

        assert!(release_idle_session_in(&state, "idle").await);
        assert!(!release_idle_session_in(&state, "idle").await);
        assert!(!release_idle_session_in(&state, "busy").await);
        assert!(!release_idle_session_in(&state, "bg").await);
        assert!(!release_idle_session_in(&state, "attn").await);

        let agents = state.agents.read().await;
        assert!(!agents.contains_key("idle"));
        assert!(agents.contains_key("busy"));
        assert!(agents.contains_key("bg"));
        assert!(agents.contains_key("attn"));
    }
}
