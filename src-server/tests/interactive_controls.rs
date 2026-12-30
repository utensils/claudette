//! Error-path tests for the new interactive-control RPC handlers added in
//! Phase 2 (mobile iOS foundation). The happy path requires writing
//! `control_response` lines back to a running `claude` subprocess and
//! isn't viable in CI, but the validation logic (lookup-before-remove,
//! tool-name dispatch, queue depth) is covered here so a regression that
//! e.g. drains the pending entry on the wrong tool gets caught.
//!
//! Tests call the handler helper functions directly so each case can
//! seed the in-memory session map before the call.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use claudette::plugin_runtime::PluginRegistry;
use claudette::remote_access::Role;
use claudette_server::handler::{
    ApprovalKind, handle_steer_queued_chat_message, handle_submit_agent_answer,
    handle_submit_approval,
};
use claudette_server::ws::{AgentSessionState, PendingPermission, ServerState};

async fn make_state() -> Arc<ServerState> {
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("test.db");
    let _ = claudette::db::Database::open(&db_path).unwrap();
    let worktree_base = temp.path().join("workspaces");
    std::fs::create_dir_all(&worktree_base).unwrap();
    let plugins = PluginRegistry::discover(temp.path());
    Arc::new(ServerState::new_with_plugins(
        db_path,
        worktree_base,
        plugins,
    ))
}

fn session_with_pending(
    workspace_id: &str,
    tool_use_id: &str,
    tool_name: &str,
) -> AgentSessionState {
    let mut pending = HashMap::new();
    pending.insert(
        tool_use_id.to_string(),
        PendingPermission {
            child_owned: false,
            request_id: "req-fixture".to_string(),
            tool_name: tool_name.to_string(),
            original_input: serde_json::json!({"questions": []}),
        },
    );
    AgentSessionState {
        workspace_id: workspace_id.to_string(),
        session_id: uuid::Uuid::new_v4().to_string(),
        turn_count: 0,
        active_pid: None,
        custom_instructions: None,
        session_resolved_env: Default::default(),
        persistent_session: None,
        pending_permissions: pending,
        pending_message_queue: VecDeque::new(),
        queue_ticket: None,
        spawn_signature: String::new(),
        session_allowed_tools: Vec::new(),
        session_plan_mode: false,
        session_exited_plan: false,
    }
}

fn session_empty(workspace_id: &str) -> AgentSessionState {
    AgentSessionState {
        workspace_id: workspace_id.to_string(),
        session_id: uuid::Uuid::new_v4().to_string(),
        turn_count: 0,
        active_pid: None,
        custom_instructions: None,
        session_resolved_env: Default::default(),
        persistent_session: None,
        pending_permissions: HashMap::new(),
        pending_message_queue: VecDeque::new(),
        queue_ticket: None,
        spawn_signature: String::new(),
        session_allowed_tools: Vec::new(),
        session_plan_mode: false,
        session_exited_plan: false,
    }
}

/// `submit_agent_answer` against a session with no live persistent CLI
/// must error with "Agent session is not active" — important so a remote
/// client doesn't get a silent no-op when answering a stale prompt that
/// was orphaned by a CLI crash.
#[tokio::test]
async fn submit_agent_answer_errors_when_no_persistent_session() {
    let state = make_state().await;
    {
        let mut agents = state.agents.write().await;
        agents.insert(
            "chat-1".to_string(),
            session_with_pending("ws-1", "tool-1", "AskUserQuestion"),
        );
    }

    let mut answers = HashMap::new();
    answers.insert("Q".to_string(), "A".to_string());
    let err = handle_submit_agent_answer(
        &state,
        "chat-1",
        "tool-1",
        answers,
        None,
        None,
        Role::Collaborator,
    )
    .await
    .expect_err("must error when no persistent session");
    assert!(
        err.contains("Agent session is not active"),
        "unexpected error: {err}"
    );
}

/// Session not found at all → distinct error so the client can tell
/// "stale chat session" from "ghost permission entry".
#[tokio::test]
async fn submit_agent_answer_errors_when_session_unknown() {
    let state = make_state().await;
    let err = handle_submit_agent_answer(
        &state,
        "no-such-chat",
        "tool-x",
        HashMap::new(),
        None,
        None,
        Role::Collaborator,
    )
    .await
    .expect_err("must error on unknown session");
    assert!(err.contains("Session not found"), "unexpected error: {err}");
}

/// `submit_plan_approval` for a missing tool_use_id must list the
/// available pending ids in the error so a remote client debugging a
/// race can see what *was* pending. We can't reach the listing branch
/// without a persistent session, but the "not active" branch is also
/// a hard-block, so we accept either.
#[tokio::test]
async fn submit_plan_approval_errors_on_missing_pending() {
    let state = make_state().await;
    {
        let mut agents = state.agents.write().await;
        agents.insert("chat-3".to_string(), session_empty("ws-1"));
    }
    let err = handle_submit_approval(
        &state,
        "chat-3",
        "tool-stale",
        true,
        None,
        ApprovalKind::PlanModeOnly,
    )
    .await
    .expect_err("must error when nothing pending");
    assert!(
        err.contains("not active") || err.contains("No pending permission request"),
        "unexpected error: {err}"
    );
}

/// `steer_queued_chat_message` queues content and reports the depth.
#[tokio::test]
async fn steer_queued_chat_message_appends_to_queue() {
    let state = make_state().await;
    {
        let mut agents = state.agents.write().await;
        agents.insert(
            "chat-4".to_string(),
            AgentSessionState {
                workspace_id: "ws-1".to_string(),
                session_id: uuid::Uuid::new_v4().to_string(),
                turn_count: 1,
                active_pid: Some(12345),
                custom_instructions: None,
                session_resolved_env: Default::default(),
                persistent_session: None,
                pending_permissions: HashMap::new(),
                pending_message_queue: VecDeque::new(),
                queue_ticket: None,
                spawn_signature: String::new(),
                session_allowed_tools: Vec::new(),
                session_plan_mode: false,
                session_exited_plan: false,
            },
        );
    }

    let r1 = handle_steer_queued_chat_message(&state, "chat-4", "first", None, Vec::new())
        .await
        .unwrap();
    assert_eq!(r1["queue_depth"], 1);
    assert_eq!(r1["queued"], true);

    let r2 = handle_steer_queued_chat_message(&state, "chat-4", "second", None, Vec::new())
        .await
        .unwrap();
    assert_eq!(r2["queue_depth"], 2);

    let agents = state.agents.read().await;
    let session = agents.get("chat-4").expect("session must still exist");
    assert_eq!(session.pending_message_queue.len(), 2);
    assert_eq!(session.pending_message_queue[0].content, "first");
    assert_eq!(session.pending_message_queue[1].content, "second");
}

/// `steer_queued_chat_message` rejects empty / whitespace-only content
/// because dispatching it as a `claude --resume` user message creates a
/// phantom DB row and does nothing useful.
#[tokio::test]
async fn steer_queued_chat_message_rejects_empty_content() {
    let state = make_state().await;
    {
        let mut agents = state.agents.write().await;
        agents.insert("chat-5".to_string(), session_empty("ws-1"));
    }

    for empty in ["", "   ", "\n\t  \n"] {
        let err = handle_steer_queued_chat_message(&state, "chat-5", empty, None, Vec::new())
            .await
            .expect_err("empty content must error");
        assert!(
            err.contains("empty"),
            "expected error to mention empty, got: {err}"
        );
    }
}

/// `steer_queued_chat_message` on an unknown session errors cleanly so
/// the client surfaces "stale session" rather than queueing into a ghost.
#[tokio::test]
async fn steer_queued_chat_message_errors_on_unknown_session() {
    let state = make_state().await;
    let err = handle_steer_queued_chat_message(&state, "no-such", "hi", None, Vec::new())
        .await
        .expect_err("unknown session must error");
    assert!(err.contains("Session not found"), "unexpected error: {err}");
}

async fn read_stdin_line(
    reader: &mut tokio::io::BufReader<tokio::io::DuplexStream>,
) -> serde_json::Value {
    use tokio::io::AsyncBufReadExt;
    let mut line = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        reader.read_line(&mut line),
    )
    .await
    .expect("timed out waiting for control_response line")
    .expect("read_line");
    serde_json::from_str(line.trim()).expect("valid JSON line on stdin")
}

async fn assert_no_extra_stdin_line(reader: &mut tokio::io::BufReader<tokio::io::DuplexStream>) {
    use tokio::io::AsyncBufReadExt;
    let mut line = String::new();
    let res = tokio::time::timeout(
        std::time::Duration::from_millis(80),
        reader.read_line(&mut line),
    )
    .await;
    assert!(
        res.is_err(),
        "expected exactly one response on stdin, but got extra line: {line:?}"
    );
}

#[tokio::test]
async fn idle_subagent_bash_in_full_mode_sends_single_clean_allow_response() {
    use claudette::agent::{AgentEvent, PersistentSession, parse_stream_line};
    use claudette_server::subagents::observe_process;

    let state = std::sync::Arc::new(make_state().await);
    let (ps, stdin_reader, in_tx) = PersistentSession::new_in_memory_for_test(4242);
    let rx = ps.subscribe();
    let replay = ps.child_control_replay();
    let ps = std::sync::Arc::new(ps);

    {
        let mut session = session_empty("ws-1");
        session.persistent_session = Some(std::sync::Arc::clone(&ps));
        session.session_allowed_tools = vec!["*".to_string()];
        state
            .agents
            .write()
            .await
            .insert("chat-idle-bash".into(), session);
    }

    observe_process(
        std::sync::Arc::clone(&state),
        "ws-1".into(),
        "chat-idle-bash".into(),
        4242,
        1,
        rx,
        replay,
    );
    tokio::task::yield_now().await;

    // Emit a subagent Bash permission request while the parent session is idle.
    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(
                r#"{"type":"control_request","request_id":"req-idle-bash","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_bash_1","input":{"command":"ls -la"},"agent_id":"sub-agent-1"}}"#,
            )
            .unwrap(),
        ))
        .unwrap();

    let mut stdin = tokio::io::BufReader::new(stdin_reader);
    let written = read_stdin_line(&mut stdin).await;
    assert_eq!(written["type"], "control_response");
    assert_eq!(written["response"]["request_id"], "req-idle-bash");
    assert_eq!(written["response"]["response"]["behavior"], "allow");
    assert_eq!(
        written["response"]["response"]["updatedInput"],
        serde_json::json!({"command": "ls -la"})
    );
    assert_no_extra_stdin_line(&mut stdin).await;
}

#[tokio::test]
async fn idle_subagent_ask_user_question_registers_child_control_and_unblocks_on_answer() {
    use claudette::agent::{AgentEvent, PersistentSession, parse_stream_line};
    use claudette_server::snapshot::pending_controls_for_session;
    use claudette_server::subagents::observe_process;

    let state = std::sync::Arc::new(make_state().await);
    let mut ws_events = state.events.subscribe();
    let (ps, stdin_reader, in_tx) = PersistentSession::new_in_memory_for_test(4243);
    let rx = ps.subscribe();
    let replay = ps.child_control_replay();
    let ps = std::sync::Arc::new(ps);

    {
        let mut session = session_empty("ws-1");
        session.persistent_session = Some(std::sync::Arc::clone(&ps));
        session.session_allowed_tools = vec!["*".to_string()];
        state
            .agents
            .write()
            .await
            .insert("chat-idle-ask".into(), session);
    }

    observe_process(
        std::sync::Arc::clone(&state),
        "ws-1".into(),
        "chat-idle-ask".into(),
        4243,
        1,
        rx,
        replay,
    );
    tokio::task::yield_now().await;

    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(
                r#"{"type":"control_request","request_id":"req-idle-ask","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","tool_use_id":"toolu_ask_1","input":{"questions":[{"question":"Ship it?","options":[{"label":"Yes"}]}]},"agent_id":"sub-worker-9"}}"#,
            )
            .unwrap(),
        ))
        .unwrap();

    // Wait for the `agent-permission-prompt` broadcast event.
    let prompt_event = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let ev = ws_events.recv().await.unwrap();
            if ev["event"] == "agent-permission-prompt" {
                break ev;
            }
        }
    })
    .await
    .expect("expected agent-permission-prompt");

    assert_eq!(prompt_event["payload"]["child_owned"], true);
    assert_eq!(prompt_event["payload"]["tool_name"], "AskUserQuestion");
    assert_eq!(
        prompt_event["payload"]["input"]["subagent_run_id"],
        "sub-worker-9"
    );
    let host_tool_use_id = prompt_event["payload"]["tool_use_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Snapshot also exposes `child_owned = true` so reconnecting clients recover it.
    {
        let agents = state.agents.read().await;
        let controls = pending_controls_for_session(agents.get("chat-idle-ask"));
        assert_eq!(controls.len(), 1);
        assert!(controls[0].child_owned);
        assert_eq!(controls[0].tool_use_id, host_tool_use_id);
        assert_eq!(controls[0].input["subagent_run_id"], "sub-worker-9");
    }

    // Answer it: one clean `control_response` written to stdin (without synthetic `subagent_run_id`).
    let mut answers = HashMap::new();
    answers.insert("Ship it?".to_string(), "Yes".to_string());
    handle_submit_agent_answer(
        &state,
        "chat-idle-ask",
        &host_tool_use_id,
        answers,
        None,
        None,
        Role::Collaborator,
    )
    .await
    .expect("submit answer");

    let mut stdin = tokio::io::BufReader::new(stdin_reader);
    let written = read_stdin_line(&mut stdin).await;
    assert_eq!(written["type"], "control_response");
    assert_eq!(written["response"]["request_id"], "req-idle-ask");
    assert_eq!(written["response"]["response"]["behavior"], "allow");
    assert_eq!(
        written["response"]["response"]["updatedInput"]["answers"]["Ship it?"],
        "Yes"
    );
    assert!(
        written["response"]["response"]["updatedInput"]
            .get("subagent_run_id")
            .is_none(),
        "synthetic subagent_run_id must be stripped from updatedInput: {written}"
    );
    assert_no_extra_stdin_line(&mut stdin).await;
}

#[tokio::test]
async fn hosted_turn_and_post_turn_idle_requests_each_receive_exactly_one_response() {
    use claudette::agent::{AgentEvent, PersistentSession, parse_stream_line};
    use claudette_server::handler::{TurnBridgeContext, spawn_turn_event_bridge};
    use claudette_server::subagents::observe_process;

    let state = std::sync::Arc::new(make_state().await);
    let (ps, stdin_reader, in_tx) = PersistentSession::new_in_memory_for_test(4244);
    let rx = ps.subscribe();
    let replay = ps.child_control_replay();
    let ps = std::sync::Arc::new(ps);

    {
        let mut session = session_empty("ws-1");
        session.persistent_session = Some(std::sync::Arc::clone(&ps));
        session.session_allowed_tools = vec!["*".to_string()];
        state
            .agents
            .write()
            .await
            .insert("chat-hosted-and-idle".into(), session);
    }

    observe_process(
        std::sync::Arc::clone(&state),
        "ws-1".into(),
        "chat-hosted-and-idle".into(),
        4244,
        1,
        rx,
        replay,
    );

    let turn_handle = ps
        .send_turn_with_uuid("run tests", &[], "u-hosted-1")
        .await
        .expect("send_turn");
    spawn_turn_event_bridge(
        std::sync::Arc::clone(&state),
        TurnBridgeContext {
            workspace_id: "ws-1".into(),
            chat_session_id: "chat-hosted-and-idle".into(),
            worktree_path: String::new(),
            user_msg_id: "m-1".into(),
        },
        turn_handle,
    );

    let mut stdin = tokio::io::BufReader::new(stdin_reader);
    // Drain the initial user prompt written by `send_turn_with_uuid`.
    let prompt_line = read_stdin_line(&mut stdin).await;
    assert_eq!(prompt_line["type"], "user");

    // 1. Hosted turn begins and issues a main-session Bash request -> 1 response.
    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(r#"{"type":"system","subtype":"init"}"#).unwrap(),
        ))
        .unwrap();
    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(
                r#"{"type":"user","message":{"role":"user","content":"run tests"},"uuid":"u-hosted-1"}"#,
            )
            .unwrap(),
        ))
        .unwrap();
    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(
                r#"{"type":"control_request","request_id":"req-during-hosted","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_h1","input":{"command":"cargo test"}}}"#,
            )
            .unwrap(),
        ))
        .unwrap();

    let first = read_stdin_line(&mut stdin).await;
    assert_eq!(first["type"], "control_response");
    assert_eq!(first["response"]["request_id"], "req-during-hosted");
    assert_eq!(first["response"]["response"]["behavior"], "allow");
    assert_no_extra_stdin_line(&mut stdin).await;

    // 2. Hosted turn ends, and immediately afterward a background subagent
    //    sends a Bash request -> 1 response.
    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(r#"{"type":"result","subtype":"success"}"#).unwrap(),
        ))
        .unwrap();
    in_tx
        .send(AgentEvent::Stream(
            parse_stream_line(
                r#"{"type":"control_request","request_id":"req-right-after-end","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"toolu_after1","input":{"command":"git status"},"agent_id":"sub-after"}}"#,
            )
            .unwrap(),
        ))
        .unwrap();

    let second = read_stdin_line(&mut stdin).await;
    assert_eq!(second["type"], "control_response");
    assert_eq!(second["response"]["request_id"], "req-right-after-end");
    assert_eq!(second["response"]["response"]["behavior"], "allow");
    assert_eq!(
        second["response"]["response"]["updatedInput"],
        serde_json::json!({"command": "git status"})
    );
    assert_no_extra_stdin_line(&mut stdin).await;
}

/// This server queues no post for approval: a reviewer's child agent that asks
/// to post while the parent is idle is refused, its reads still run.
#[tokio::test]
async fn idle_review_posts_are_refused_without_a_prompt() {
    use claudette::agent::{AgentEvent, PersistentSession, parse_stream_line};
    use claudette_server::subagents::observe_process;

    let state = make_state().await;
    let (ps, stdin_reader, in_tx) = PersistentSession::new_in_memory_for_test(4250);
    let (rx, replay) = (ps.subscribe(), ps.child_control_replay());
    let mut session = session_empty("ws-1");
    session.persistent_session = Some(Arc::new(ps));
    session.session_allowed_tools = claudette::permissions::tools_for_level("review");
    state.agents.write().await.insert("chat-r".into(), session);
    observe_process(
        Arc::clone(&state),
        "ws-1".into(),
        "chat-r".into(),
        4250,
        1,
        rx,
        replay,
    );

    let mut stdin = tokio::io::BufReader::new(stdin_reader);
    for (command, behavior) in [
        (
            "gh pr comment https://github.com/o/r/pull/7 --body 'ok'",
            "deny",
        ),
        ("git push", "deny"),
        ("gh pr view 7", "allow"),
    ] {
        let line = serde_json::json!({
            "type": "control_request",
            "request_id": command,
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "tool_use_id": command,
                "input": { "command": command },
                "agent_id": "worker-1",
            },
        });
        in_tx
            .send(AgentEvent::Stream(
                parse_stream_line(&line.to_string()).unwrap(),
            ))
            .unwrap();
        let written = read_stdin_line(&mut stdin).await;
        assert_eq!(written["response"]["request_id"], command);
        assert_eq!(
            written["response"]["response"]["behavior"], behavior,
            "{command}"
        );
    }
    let agents = state.agents.read().await;
    assert!(agents["chat-r"].pending_permissions.is_empty());
}

/// At `standard`, a child agent's request waits for a client even while the
/// parent is idle. Two can wait at once, each is answered on its own, and every
/// client is told when one is settled.
#[tokio::test]
async fn idle_standard_requests_wait_for_an_answer() {
    use claudette::agent::{AgentEvent, PersistentSession, parse_stream_line};
    use claudette_server::subagents::observe_process;

    // Keeps its directory: whether anyone can answer is read from the database.
    let temp = tempfile::tempdir().unwrap();
    let db_path = temp.path().join("test.db");
    claudette::db::Database::open(&db_path).unwrap();
    let state = Arc::new(ServerState::new(db_path, temp.path().join("ws")));
    let (ps, stdin_reader, in_tx) = PersistentSession::new_in_memory_for_test(4251);
    let (rx, replay) = (ps.subscribe(), ps.child_control_replay());
    let mut session = session_empty("ws-1");
    session.persistent_session = Some(Arc::new(ps));
    session.session_allowed_tools = claudette::permissions::tools_for_level("standard");
    state.agents.write().await.insert("chat-s".into(), session);
    observe_process(
        Arc::clone(&state),
        "ws-1".into(),
        "chat-s".into(),
        4251,
        1,
        rx,
        replay,
    );

    let mut stdin = tokio::io::BufReader::new(stdin_reader);
    for command in ["git push", "make"] {
        let line = serde_json::json!({
            "type": "control_request",
            "request_id": command,
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "tool_use_id": command,
                "input": { "command": command },
                "agent_id": "worker-1",
            },
        });
        in_tx
            .send(AgentEvent::Stream(
                parse_stream_line(&line.to_string()).unwrap(),
            ))
            .unwrap();
    }
    let id_of = |command: &'static str| {
        let state = Arc::clone(&state);
        async move {
            for _ in 0..200 {
                let agents = state.agents.read().await;
                if let Some((id, _)) = agents["chat-s"]
                    .pending_permissions
                    .iter()
                    .find(|(_, p)| p.request_id == command)
                {
                    return id.clone();
                }
                drop(agents);
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("`{command}` was not held");
        }
    };
    let (push, make) = (id_of("git push").await, id_of("make").await);
    assert_no_extra_stdin_line(&mut stdin).await;

    // The later one first.
    for (id, command, approved) in [(make, "make", true), (push, "git push", false)] {
        let reason = (!approved).then(|| "not yet".to_string());
        handle_submit_approval(
            &state,
            "chat-s",
            &id,
            approved,
            reason,
            ApprovalKind::AnyApprovalTool,
        )
        .await
        .unwrap();
        let sent = read_stdin_line(&mut stdin).await;
        assert_eq!(sent["response"]["request_id"], command);
        let want = if approved {
            serde_json::json!({ "behavior": "allow", "updatedInput": { "command": command } })
        } else {
            serde_json::json!({
                "behavior": "deny",
                "message": "This Bash request was not approved: not yet",
            })
        };
        assert_eq!(sent["response"]["response"], want);
    }
    assert!(
        state.agents.read().await["chat-s"]
            .pending_permissions
            .is_empty()
    );
}
