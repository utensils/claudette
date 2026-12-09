//! Inbox (A1) on the desktop host: arms for the methods this area declares
//! (`claudette::model::capabilities::inbox`) with the desktop among their
//! hosts. Only this area's work edits this file.
//!
//! The feed itself is built by [`claudette::ops::inbox`]; this file copies
//! the desktop's agent map (sessions started from the desktop window, the
//! CLI, and paired devices alike) into its host-neutral shape and runs the
//! change watcher. The watcher starts when the machine is first shared
//! ([`start`], from `remote_host::TauriRpcHost::attach`) or on the first
//! `get_inbox` call, and runs until the app exits. Its event,
//! [`INBOX_CHANGED_EVENT`], reaches paired devices through the host's
//! `FORWARDED_EVENTS`.

#![cfg_attr(not(feature = "server"), allow(dead_code))]

use std::collections::HashMap;
use std::sync::Arc;

use claudette::ops::inbox::{
    self, ChangeDetector, INBOX_CHANGED_EVENT, InboxTracker, LivePending, LiveSession,
};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::state::{AgentSessionState, AppState};

/// Serve `method` if this area owns it on this host; `None` otherwise.
pub(super) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    match method {
        "get_inbox" => Some(get_inbox(app, params).await),
        _ => None,
    }
}

async fn get_inbox(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let tracker = start(app);
    let state = app.state::<AppState>();
    let live = live_sessions(&*state.agents.read().await, true);
    let db_path = state.db_path.clone();
    let params = params.clone();
    tokio::task::spawn_blocking(move || inbox::get_inbox(&db_path, &live, &tracker, &params))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// The desktop's agent map in the feed's host-neutral shape.
/// `with_input: false` leaves tool inputs out (change detection needs ids).
pub(crate) fn live_sessions(
    agents: &HashMap<String, AgentSessionState>,
    with_input: bool,
) -> Vec<LiveSession> {
    agents
        .iter()
        .map(|(chat_session_id, agent)| LiveSession {
            chat_session_id: chat_session_id.clone(),
            workspace_id: agent.workspace_id.clone(),
            running: agent.active_pid.is_some(),
            pending: agent
                .pending_permissions
                .iter()
                .map(|(tool_use_id, p)| LivePending {
                    tool_use_id: tool_use_id.clone(),
                    tool_name: p.tool_name.clone(),
                    input: if with_input {
                        p.original_input.clone()
                    } else {
                        Value::Null
                    },
                })
                .collect(),
        })
        .collect()
}

/// The app's inbox tracker, managed state once started.
struct InboxRuntime(Arc<InboxTracker>);

/// Start the change watcher if it is not running, and return the tracker
/// `get_inbox` shares with it. Idempotent.
pub(crate) fn start(app: &AppHandle) -> Arc<InboxTracker> {
    if let Some(runtime) = app.try_state::<InboxRuntime>() {
        return Arc::clone(&runtime.0);
    }
    let tracker = Arc::new(InboxTracker::new());
    // `manage` refuses a second value: a racing caller keeps the first.
    if !app.manage(InboxRuntime(Arc::clone(&tracker))) {
        return Arc::clone(&app.state::<InboxRuntime>().0);
    }
    let for_stream = Arc::clone(&tracker);
    app.listen_any("agent-stream", move |event| {
        if let Ok(payload) = serde_json::from_str::<Value>(event.payload()) {
            for_stream.observe_stream_payload(&payload);
        }
    });
    let app = app.clone();
    let for_watch = Arc::clone(&tracker);
    tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(inbox::POLL_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut detector = ChangeDetector::new();
        loop {
            ticks.tick().await;
            let live = {
                let state = app.state::<AppState>();
                let agents = state.agents.read().await;
                live_sessions(&agents, false)
            };
            for_watch.observe(&live, inbox::now_ms());
            for workspace_id in detector.sample(&live) {
                let _ = app.emit(INBOX_CHANGED_EVENT, inbox::changed_payload(&workspace_id));
            }
        }
    });
    tracker
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::tests::fresh_agent_state;
    use crate::state::PendingPermission;
    use claudette::db::Database;
    use serde_json::json;

    fn pending(tool_name: &str, input: Value) -> PendingPermission {
        PendingPermission {
            child_owned: false,
            request_id: "req".into(),
            tool_name: tool_name.into(),
            original_input: input,
        }
    }

    /// A session started from the desktop window (it only exists in the
    /// desktop's own agent map) shows its pending prompt in the feed.
    #[test]
    fn a_desktop_started_sessions_prompt_is_in_the_feed() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("t.db");
        let chat_id = {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&claudette::model::Repository {
                id: "r1".into(),
                path: "/r".into(),
                name: "Repo".into(),
                path_slug: "repo".into(),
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
            db.insert_workspace(&claudette::model::Workspace {
                id: "w1".into(),
                repository_id: "r1".into(),
                name: "fix-bug".into(),
                branch_name: "claudette/fix-bug".into(),
                worktree_path: None,
                status: claudette::model::WorkspaceStatus::Active,
                agent_status: claudette::model::AgentStatus::Idle,
                status_line: String::new(),
                created_at: String::new(),
                sort_order: 0,
                input_values: None,
                sleeping: false,
            })
            .unwrap();
            db.create_chat_session("w1").unwrap().id
        };

        // As `queue_control_prompt` leaves it for a desktop-window turn.
        let mut agent = fresh_agent_state("cli", Some(7));
        agent.pending_permissions.insert(
            "tu-ask".into(),
            pending(
                "AskUserQuestion",
                json!({"questions": [{"question": "Ship it?", "options": [{"label": "Yes"}]}]}),
            ),
        );
        agent.pending_permissions.insert(
            "tu-codex".into(),
            pending(
                "codex_request_command_approval",
                json!({"command": "rm -rf build"}),
            ),
        );
        let agents = HashMap::from([(chat_id.clone(), agent)]);

        let tracker = InboxTracker::new();
        let feed = inbox::get_inbox(
            &db_path,
            &live_sessions(&agents, true),
            &tracker,
            &json!({}),
        )
        .unwrap();
        let items = feed["needs_you"].as_array().unwrap();
        assert_eq!(items.len(), 2, "{feed}");
        let ask = items.iter().find(|i| i["tool_use_id"] == "tu-ask").unwrap();
        assert_eq!(ask["kind"], "question");
        assert_eq!(ask["answer_method"], "submit_agent_answer");
        assert_eq!(ask["chat_session_id"], chat_id);
        assert_eq!(ask["workspace_name"], "fix-bug");
        assert_eq!(ask["questions"][0]["question"], "Ship it?");
        let codex = items
            .iter()
            .find(|i| i["tool_use_id"] == "tu-codex")
            .unwrap();
        assert_eq!(codex["kind"], "permission");
        assert_eq!(codex["answer_method"], "submit_agent_approval");
        assert_eq!(codex["target"], "rm -rf build");
        assert_eq!(feed["running"][0]["chat_session_id"], chat_id);
        assert_eq!(feed["summary"]["needs_you"], 2);
        assert_eq!(feed["summary"]["running"], 1);
    }

    /// A prompt answered from two clients at once reaches the agent once;
    /// the other answer gets the "no longer pending" error. Uses the
    /// Claudette MCP prompt path, which answers through a channel rather
    /// than a running CLI's stdin.
    #[tokio::test]
    async fn a_prompt_answered_twice_at_once_is_delivered_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::new(
            dir.path().join("t.db"),
            dir.path().join("wt"),
            claudette::plugin_runtime::PluginRegistry::discover(dir.path()),
        ));
        let mut agent = fresh_agent_state("cli", Some(7));
        agent
            .pending_permissions
            .insert("tu".into(), pending("AskUserQuestion", json!({})));
        state.agents.write().await.insert("chat".into(), agent);
        let mut reply = state.register_mcp_reply("tu".into(), "chat".into()).await;

        let answer = |n: u32| {
            let state = Arc::clone(&state);
            tokio::spawn(async move {
                crate::commands::chat::interaction::submit_mcp_answer(
                    &state,
                    "chat",
                    "tu",
                    "AskUserQuestion",
                    json!({ "from": n }),
                )
                .await
            })
        };
        let (a, b) = tokio::join!(answer(1), answer(2));
        let results = [a.unwrap(), b.unwrap()];
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        let err = results.iter().find_map(|r| r.clone().err()).unwrap();
        assert!(inbox::is_no_longer_pending(&err), "{err}");
        assert!(reply.try_recv().is_ok(), "the agent got no answer");
        assert!(
            state.agents.read().await["chat"]
                .pending_permissions
                .is_empty()
        );
        // Once answered, it is gone from the feed's source.
        let live = live_sessions(&*state.agents.read().await, false);
        assert!(live[0].pending.is_empty());
    }
}
