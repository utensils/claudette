use super::*;
use crate::state::tests_support::{repository, workspace};
use claudette::agent::parse_stream_line;
use claudette::db::Database;
use claudette::model::{ChatMessage, ChatRole, ConversationCheckpoint};

fn checkpoint(db: &Database, cs: &str, id: &str) {
    db.insert_chat_message(&ChatMessage {
        id: id.into(),
        workspace_id: "w".into(),
        chat_session_id: cs.into(),
        role: ChatRole::Assistant,
        content: "Submitted".into(),
        cost_usd: None,
        duration_ms: None,
        created_at: String::new(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
    })
    .unwrap();
    db.insert_checkpoint(&ConversationCheckpoint {
        id: id.into(),
        workspace_id: "w".into(),
        chat_session_id: cs.into(),
        message_id: id.into(),
        commit_hash: None,
        has_file_state: false,
        turn_index: 1,
        message_count: 1,
        created_at: String::new(),
    })
    .unwrap();
}

fn setup() -> (tempfile::TempDir, Worker, Database) {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repository("r")).unwrap();
    db.insert_workspace(&workspace("w")).unwrap();
    let (emitter, _) = crate::backend::Emitter::test_pair();
    let worker = Worker {
        emitter,
        db_path,
        running: Default::default(),
        runtime: Default::default(),
    };
    (dir, worker, db)
}

fn signal(raw: &str) -> Signal {
    Signal::capture(&AgentEvent::Stream(parse_stream_line(raw).unwrap())).unwrap()
}

fn saved(db: &Database, cs: &str) -> TurnToolActivity {
    db.list_completed_turns_for_session(cs)
        .unwrap()
        .pop()
        .unwrap()
        .activities
        .pop()
        .unwrap()
}

#[tokio::test]
async fn workflow_terminal_events_before_and_after_insert_leave_forks_untouched() {
    let (_dir, w, db) = setup();
    for (i, early) in [false, true].into_iter().enumerate() {
        let cs = db.create_chat_session("w").unwrap().id;
        let fork = db.create_chat_session("w").unwrap().id;
        let generation = db.begin_subagent_generation(&cs).unwrap();
        let cp = format!("checkpoint{i}");
        let other = format!("fork{i}");
        checkpoint(&db, &cs, &cp);
        checkpoint(&db, &fork, &other);
        let store = Store::default();
        store
            .observe(&w, &cs, generation, Signal::Begin("scan".into(), true))
            .await;
        store.observe(&w,&cs,generation,signal(r#"{"type":"system","subtype":"task_progress","tool_use_id":"scan","task_id":"watch","workflow_progress":[{"type":"workflow_agent","index":1,"label":"first","state":"error"},{"type":"workflow_agent","index":2,"label":"second","state":"progress"}]}"#)).await;
        let finish = || {
            signal(
                r#"{"type":"system","subtype":"task_notification","task_id":"watch","status":"completed"}"#,
            )
        };
        if early {
            store.observe(&w, &cs, generation, finish()).await;
        }
        let tool = super::super::new_activity("scan", "Workflow", 0, 0);
        let mut fork_tool = super::super::new_activity("scan", "Workflow", 0, 0);
        fork_tool.checkpoint_id = other.clone();
        db.save_turn_tool_activities(&other, 1, &[fork_tool])
            .unwrap();
        store
            .save(&w, &cs, cp, 1, vec![tool], String::new(), None)
            .await
            .unwrap();
        if !early {
            store.observe(&w, &cs, generation, finish()).await;
        }
        let t = saved(&db, &cs);
        assert_eq!(t.agent_task_id.as_deref(), Some("watch"));
        assert_eq!(t.agent_status.as_deref(), Some("completed"));
        let card = Card::from_saved(&t);
        assert_eq!(card.agents[0].state, "error");
        assert_eq!(card.agents[1].state, "done");
        assert!(saved(&db, &fork).agent_status.is_none());
        assert_eq!(sweep(&w, &fork, false).await.unwrap(), 0);
        w.running.lock().unwrap().insert(fork.clone(), 14);
        assert_eq!(sweep(&w, &fork, true).await.unwrap(), 0);
        w.running.lock().unwrap().remove(&fork);
        assert_eq!(sweep(&w, &fork, true).await.unwrap(), 1);
        assert_eq!(saved(&db, &fork).agent_status.as_deref(), Some("stopped"));
        assert_eq!(sweep(&w, &fork, true).await.unwrap(), 0);
    }
}

#[tokio::test]
async fn observed_model_and_late_usage_reach_only_the_original_agent_card() {
    let (dir, w, db) = setup();
    let cs = db.create_chat_session("w").unwrap().id;
    let generation = db.begin_subagent_generation(&cs).unwrap();
    checkpoint(&db, &cs, "cp");
    let usage = serde_json::from_value(serde_json::json!({
        "message_id":"cp", "chat_session_id":cs, "workspace_id":"w", "created_at":"2026-12-21"
    }))
    .unwrap();
    db.upsert_turn_usage(&usage).unwrap();
    let store = Store::default();
    store
        .observe(&w, &cs, generation, Signal::Begin("agent".into(), false))
        .await;
    store
        .observe(
            &w,
            &cs,
            generation,
            Signal::Windows(vec![("claude-haiku-4-5".into(), 200000)]),
        )
        .await;
    let mut item = super::super::new_activity("agent", "Agent", 0, 0);
    item.input_json = r#"{"model":"haiku"}"#.into();
    store
        .save(
            &w,
            &cs,
            "cp".into(),
            1,
            vec![item],
            dir.path().to_string_lossy().into_owned(),
            Some("opus".into()),
        )
        .await
        .unwrap();
    assert_eq!(saved(&db, &cs).agent_model.as_deref(), Some("haiku"));
    store.observe(&w,&cs,generation,signal(r#"{"type":"assistant","parent_tool_use_id":"agent","message":{"role":"assistant","content":[],"model":"claude-haiku-4-5"}}"#)).await;
    store.observe(&w,&cs,generation,signal(r#"{"type":"system","subtype":"task_notification","tool_use_id":"agent","status":"completed","summary":"Checked","usage":{"total_tokens":905,"duration_ms":980,"tool_uses":3}}"#)).await;
    let t = saved(&db, &cs);
    assert_eq!(t.agent_model.as_deref(), Some("claude-haiku-4-5"));
    assert_eq!(t.agent_model_source.as_deref(), Some("input"));
    assert_eq!(t.agent_context_window, Some(200000));
    assert_eq!(t.agent_tool_use_count, Some(3));
    assert_eq!(t.agent_total_tokens, Some(905));
    assert_eq!(t.agent_duration_ms, Some(980));
    assert_eq!(
        db.get_turn_usage("cp").unwrap().unwrap().subagent_tokens,
        Some(905)
    );
    assert_eq!(t.agent_result_text.as_deref(), Some("Checked"));
}

#[tokio::test]
async fn disconnect_settles_only_its_own_background_rows_after_process_replacement() {
    let (_dir, w, db) = setup();
    let cs = db.create_chat_session("w").unwrap().id;
    let generation = db.begin_subagent_generation(&cs).unwrap();
    checkpoint(&db, &cs, "first");
    let store = Store::default();
    let mut tools = Vec::new();
    for (i, name) in ["Agent", "Workflow", "Task"].into_iter().enumerate() {
        let mut t = super::super::new_activity(name, name, i, 0);
        t.input_json = r#"{"run_in_background":true}"#.into();
        tools.push(t);
        store
            .observe(
                &w,
                &cs,
                generation,
                Signal::Begin(name.into(), name == "Workflow"),
            )
            .await;
        store.observe(&w,&cs,generation,signal(&format!(r#"{{"type":"system","subtype":"task_started","tool_use_id":"{name}","task_id":"task-{name}"}}"#))).await;
    }
    store
        .save(&w, &cs, "first".into(), 1, tools, String::new(), None)
        .await
        .unwrap();
    assert!(store.busy(), "background work outlives its turn");
    db.begin_subagent_generation(&cs).unwrap();
    checkpoint(&db, &cs, "second");
    let mut replacement = super::super::new_activity("Agent", "Agent", 0, 0);
    replacement.checkpoint_id = "second".into();
    replacement.agent_status = Some("running".into());
    db.save_turn_tool_activities("second", 1, &[replacement])
        .unwrap();
    store.close(&w, &cs, generation).await;
    assert!(!store.busy());
    let turns = db.list_completed_turns_for_session(&cs).unwrap();
    let rows: Vec<_> = turns.iter().flat_map(|t| &t.activities).collect();
    assert_eq!(rows.len(), 4);
    for row in rows {
        let expected = if row.checkpoint_id == "first" {
            "stopped"
        } else {
            "running"
        };
        assert_eq!(
            row.agent_status.as_deref(),
            Some(expected),
            "{}",
            row.tool_name
        );
    }
}

#[tokio::test]
async fn launch_receipt_and_synthetic_task_id_finish_without_trusting_user_text() {
    let (_dir, w, db) = setup();
    let cs = db.create_chat_session("w").unwrap().id;
    let generation = db.begin_subagent_generation(&cs).unwrap();
    checkpoint(&db, &cs, "first");
    let store = Store::default();
    let mut receipts = Receipts::default();
    let mut read = |json: &str| {
        let mut signals = Vec::new();
        receipts.read(&AgentEvent::Stream(parse_stream_line(json).unwrap()), |s| {
            signals.push(s)
        });
        signals
    };
    for raw in [
        r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","name":"Workflow","id":"scan"},{"type":"tool_use","name":"Workflow","id":"bad"}]}}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"scan","content":"Workflow launched in background. Task ID: wf_99."},{"type":"tool_result","tool_use_id":"bad","is_error":true,"content":"Tool unavailable"}]}}"#,
    ] {
        for signal in read(raw) {
            store.observe(&w, &cs, generation, signal).await;
        }
    }
    let tools = ["scan", "bad"]
        .into_iter()
        .enumerate()
        .map(|(i, id)| super::super::new_activity(id, "Workflow", i, 0))
        .collect();
    store
        .save(&w, &cs, "first".into(), 1, tools, String::new(), None)
        .await
        .unwrap();
    let turns = db.list_completed_turns_for_session(&cs).unwrap();
    let rows = &turns[0].activities;
    assert_eq!(rows[0].agent_task_id.as_deref(), Some("wf_99"));
    assert_eq!(rows[0].agent_status.as_deref(), Some("running"));
    assert_eq!(rows[1].agent_status.as_deref(), Some("failed"));
    let raw = r#"{"type":"user","isSynthetic":true,"message":{"role":"user","content":"<task-notification><task-id>wf_99</task-id><status>completed</status><summary>ready</summary></task-notification>"}}"#;
    assert!(read(&raw.replace("true", "false")).is_empty());
    for signal in read(raw) {
        store.observe(&w, &cs, generation, signal).await;
    }
    let turns = db.list_completed_turns_for_session(&cs).unwrap();
    let rows = &turns[0].activities;
    assert_eq!(rows[0].agent_status.as_deref(), Some("completed"));
    assert_eq!(rows[0].agent_result_text.as_deref(), Some("ready"));
    assert_eq!(rows[1].agent_status.as_deref(), Some("failed"));
}

#[tokio::test]
async fn hooks_record_what_a_background_agent_did_after_its_turn() {
    let (_dir, w, db) = setup();
    let cs = db.create_chat_session("w").unwrap().id;
    let generation = db.begin_subagent_generation(&cs).unwrap();
    checkpoint(&db, &cs, "cp");
    let store = Store::default();
    let hook = |event: &str, id: &str, name: &str| {
        Signal::Hook(serde_json::json!({
            "hook_event_name": event, "agent_id": "a1", "agent_type": "Explore",
            "tool_use_id": id, "tool_name": name,
            "tool_input": {"todos": [{"content": "Look", "status": "completed"}]},
        }))
    };
    let see = |s| store.observe(&w, &cs, generation, s);
    // The first call can arrive before the stream names the agent.
    see(hook("PreToolUse", "c1", "TodoWrite")).await;
    see(Signal::Begin("tool".into(), false)).await;
    see(signal(
        r#"{"type":"system","subtype":"task_started","tool_use_id":"tool","task_id":"a1"}"#,
    ))
    .await;
    let mut tool = super::super::new_activity("tool", "Agent", 0, 0);
    tool.input_json = r#"{"run_in_background":true}"#.into();
    store
        .save(&w, &cs, "cp".into(), 1, vec![tool], String::new(), None)
        .await
        .unwrap();
    let calls = |db: &Database| -> Vec<serde_json::Value> {
        serde_json::from_str(&saved(db, &cs).agent_tool_calls_json).unwrap()
    };
    assert_eq!(calls(&db)[0]["status"], "running");
    see(hook("PostToolUse", "c1", "TodoWrite")).await;
    see(hook("PostToolUseFailure", "c2", "Read")).await;
    assert_eq!(calls(&db).len(), 1, "written once, when the agent stops");
    assert!(store.busy());
    see(Signal::Hook(serde_json::json!({
        "hook_event_name": "SubagentStop", "agent_id": "a1",
        "last_assistant_message": "All done",
        "claudette_agent_thinking_blocks": ["hm"],
    })))
    .await;
    assert!(!store.busy());
    let all = calls(&db);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0]["status"], "completed");
    assert!(all[0]["startedAt"].is_string() && all[0]["completedAt"].is_string());
    assert_eq!(all[1]["status"], "failed");
    // The notification still adds the totals, and keeps the answer.
    see(signal(
        r#"{"type":"system","subtype":"task_notification","task_id":"a1","status":"completed","summary":"Agent finished","usage":{"total_tokens":42,"tool_uses":2,"duration_ms":5}}"#,
    ))
    .await;
    let row = saved(&db, &cs);
    assert_eq!(row.agent_result_text.as_deref(), Some("All done"));
    assert_eq!(row.agent_thinking_blocks_json, r#"["hm"]"#);
    assert_eq!(row.agent_total_tokens, Some(42));
    assert_eq!(row.agent_tool_use_count, Some(2));
    assert_eq!(calls(&db).len(), 2);
}

#[tokio::test]
async fn a_live_card_carries_its_calls_without_their_contents() {
    let (_dir, w, db) = setup();
    let cs = db.create_chat_session("w").unwrap().id;
    let generation = db.begin_subagent_generation(&cs).unwrap();
    let store = Store::default();
    let see = |s| store.observe(&w, &cs, generation, s);
    see(Signal::Begin("tool".into(), false)).await;
    see(signal(
        r#"{"type":"system","subtype":"task_started","tool_use_id":"tool","task_id":"a1"}"#,
    ))
    .await;
    let file = "line\n".repeat(20_000);
    for (event, id) in [
        ("PreToolUse", "c1"),
        ("PostToolUse", "c1"),
        ("PreToolUse", "c2"),
    ] {
        see(Signal::Hook(serde_json::json!({
            "hook_event_name": event, "agent_id": "a1", "tool_use_id": id,
            "tool_name": "Write", "tool_input": {"file_path": "a.rs", "content": file},
            "tool_response": {"content": file},
        })))
        .await;
    }
    let state = store.0.lock().await;
    let card = &state.activities["tool"].card;
    assert_eq!(card.task.as_deref(), Some("a1"));
    assert!(card.started.is_some() && card.seen >= card.started);
    use crate::chat_state::steps::Outcome;
    let steps: Vec<_> = card.steps.iter().map(|s| (&*s.id, s.outcome)).collect();
    assert_eq!(steps, [("c1", Outcome::Done), ("c2", Outcome::Running)]);
    assert!(format!("{card:?}").len() < 5_000);
}
