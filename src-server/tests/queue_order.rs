//! A message a client sends while others wait for a bot goes behind them.

use std::sync::Arc;

use claudette::db::Database;
use claudette::model::{AgentStatus, CodeTrust, Repository, Workspace, WorkspaceStatus};
use claudette_server::handler::dispatch;
use claudette_server::ws::{AgentSessionState, QueuedMessage, ServerState};
use serde_json::json;

fn repository(path: &std::path::Path) -> Repository {
    Repository {
        id: "r1".into(),
        name: "test".into(),
        path: path.to_string_lossy().into_owned(),
        path_slug: "test".into(),
        icon: None,
        created_at: "0".into(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: Some("main".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}

#[tokio::test]
async fn a_message_sent_while_others_wait_goes_behind_them() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("test.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repository(root.path())).unwrap();
    db.insert_workspace(&Workspace {
        id: "w".into(),
        repository_id: "r1".into(),
        name: "w".into(),
        branch_name: "b".into(),
        // No agent can start here.
        worktree_path: Some(root.path().join("gone").to_string_lossy().into_owned()),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: CodeTrust::Trusted,
    })
    .unwrap();
    let chat = db.default_session_id_for_workspace("w").unwrap().unwrap();

    let message = |content: &str, id: Option<&str>| QueuedMessage {
        content: content.into(),
        message_id: id.map(Into::into),
        mentioned_files: Vec::new(),
    };
    let session = AgentSessionState {
        workspace_id: "w".into(),
        session_id: "cli".into(),
        turn_count: 1,
        active_pid: None,
        custom_instructions: None,
        session_resolved_env: Default::default(),
        persistent_session: None,
        pending_permissions: Default::default(),
        pending_message_queue: [message("one", None)].into(),
        queue_ticket: Some(1),
        spawn_signature: String::new(),
        session_allowed_tools: Vec::new(),
        session_plan_mode: false,
        session_exited_plan: false,
    };
    let state = Arc::new(ServerState::new(db_path, root.path().join("workspaces")));
    state.agents.write().await.insert(chat.clone(), session);

    let params = json!({ "chat_session_id": chat, "content": "two", "message_id": "m2" });
    dispatch(&state, "send_chat_message", params).await.unwrap();

    let agents = state.agents.read().await;
    let session = &agents[&chat];
    let queued: Vec<_> = session.pending_message_queue.iter().cloned().collect();
    assert_eq!(queued, [message("one", None), message("two", Some("m2"))]);
    assert_eq!(session.active_pid, None, "no turn began");
    // The queue saves a message when it sends it.
    let saved = db.list_chat_messages_for_session(&chat).unwrap();
    assert!(saved.is_empty(), "{saved:?}");
}
