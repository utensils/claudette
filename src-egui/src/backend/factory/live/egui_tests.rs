//! The egui side of the live orchestrator: the hosts' send options and
//! backend resolution, the MCP bridge's factory payloads, notification
//! suppression, and the hooks the turn loop, Stop and the bridge call.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::bridge::Sink;
use claudette::agent_mcp::protocol::BridgePayload;
use claudette::db::Database;
use claudette::factory::dev_seed;
use claudette::model::{RecipeAgent, RoleKind};
use serde_json::{Value, json};

use super::egui_host::{
    agent_identity_in, check_backend_in, lacks_slash_commands_in, turn_options,
};
use super::host::{BackendCheck, SendSpec};
use crate::backend::mcp_bridge::EguiSink;
use crate::backend::{Emitter, Event, Worker, agent_runtime};

struct Fixture {
    _dir: tempfile::TempDir,
    db_path: PathBuf,
    seeded: dev_seed::Seeded,
}

fn seeded() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let repo = dir.path().join("seed-shop");
    std::fs::create_dir_all(&repo).unwrap();
    let db = Database::open(&db_path).unwrap();
    let seeded = dev_seed::seed(&db, &repo.to_string_lossy()).unwrap();
    Fixture {
        _dir: dir,
        db_path,
        seeded,
    }
}

fn worker(db_path: &std::path::Path) -> (Worker, std::sync::mpsc::Receiver<Event>) {
    let (emitter, rx) = Emitter::test_pair();
    let w = Worker {
        db_path: db_path.to_path_buf(),
        emitter,
        running: Arc::new(Mutex::new(HashMap::new())),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    };
    (w, rx)
}

fn sink(w: &Worker, workspace_id: &str, chat_session_id: &str) -> EguiSink {
    EguiSink {
        worker: w.clone(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        harness: AgentBackendRuntimeHarness::ClaudeCode,
        generation: 0,
    }
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

fn tool_names(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| e.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// ----------------------------------------------------------------- sends

#[test]
fn a_factory_send_carries_the_runs_level_agent_and_plan_mode() {
    let mut settings = HashMap::new();
    settings.insert("default_model".to_string(), "sonnet".to_string());
    settings.insert("thinking_enabled:s1".to_string(), "true".to_string());
    let spec = SendSpec {
        permission: "review".into(),
        backend_id: Some("codex".into()),
        model: Some("gpt-6".into()),
        effort: Some("high".into()),
        quiet_completion: false,
        plan_mode: Some(true),
    };
    let o = turn_options(&settings, "s1", &spec);
    assert_eq!(o.permission_level, "review");
    assert_eq!(o.backend_id.as_deref(), Some("codex"));
    assert_eq!(o.model.as_deref(), Some("gpt-6"));
    assert_eq!(o.effort.as_deref(), Some("high"));
    assert!(o.plan_mode);
    // The session's own composer choices still apply.
    assert!(o.thinking);

    // An agent that names nothing runs on the app's new-chat defaults.
    let plain = SendSpec {
        permission: "full".into(),
        backend_id: None,
        model: None,
        effort: None,
        quiet_completion: true,
        plan_mode: None,
    };
    let o = turn_options(&settings, "s2", &plain);
    assert_eq!(o.model.as_deref(), Some("sonnet"));
    assert_eq!(o.permission_level, "full");
    assert!(!o.plan_mode);
}

#[test]
fn backends_resolve_the_way_the_model_picker_names_them() {
    let db = Database::open_in_memory().unwrap();
    let claude = RecipeAgent {
        backend_id: Some("anthropic".into()),
        model: Some("opus".into()),
        ..Default::default()
    };
    assert_eq!(check_backend_in(&db, &claude), BackendCheck::Usable);
    assert!(!lacks_slash_commands_in(&db, &claude));
    let id = agent_identity_in(&db, Some("anthropic"), Some("opus")).unwrap();
    assert_eq!(
        (id.backend_id.as_str(), id.label.as_str()),
        ("anthropic", "Claude")
    );
    assert_eq!(id.model, "opus");
    // No model: the app's default model on Claude, else `opus`.
    assert_eq!(agent_identity_in(&db, None, None).unwrap().model, "opus");
    db.set_app_setting("default_model", "sonnet").unwrap();
    assert_eq!(agent_identity_in(&db, None, None).unwrap().model, "sonnet");

    let unknown = RecipeAgent {
        backend_id: Some("nope".into()),
        ..Default::default()
    };
    assert!(
        matches!(check_backend_in(&db, &unknown), BackendCheck::Unavailable(m) if m.contains("Unknown backend"))
    );
    // Codex with its switch off is a definite cause, so a fallback may stand in.
    db.set_app_setting("codex_enabled", "false").unwrap();
    let codex = RecipeAgent {
        backend_id: Some("codex".into()),
        ..Default::default()
    };
    assert!(matches!(
        check_backend_in(&db, &codex),
        BackendCheck::Unavailable(_)
    ));
}

// ------------------------------------------------------------ MCP bridge

#[test]
fn the_bridge_lists_factory_tools_for_members_and_none_for_others() {
    let f = seeded();
    let (w, _rx) = worker(&f.db_path);
    let lead_session = f.seeded.active.lead_session_id.clone().unwrap();
    let lead_ws = f.seeded.active.lead_workspace_id.clone();
    let listed = block(sink(&w, &lead_ws, &lead_session).handle(BridgePayload::FactoryToolList));
    assert!(listed.ok, "{listed:?}");
    let names = tool_names(listed.data.as_ref().unwrap());
    for tool in ["factory_status", "task_create", "run_spawn"] {
        assert!(names.iter().any(|n| n == tool), "{tool} missing: {names:?}");
    }

    // A plain chat in the same repository gets no factory tools (the
    // proposal tool aside).
    let db = Database::open(&f.db_path).unwrap();
    let plain = db.create_chat_session(&lead_ws).unwrap();
    let listed = block(sink(&w, &lead_ws, &plain.id).handle(BridgePayload::FactoryToolList));
    let names = tool_names(listed.data.as_ref().unwrap());
    assert!(names.iter().all(|n| n == "propose_factory"), "{names:?}");
}

#[test]
fn the_lead_calls_a_factory_tool_through_the_bridge() {
    let f = seeded();
    let (w, rx) = worker(&f.db_path);
    let lead_session = f.seeded.active.lead_session_id.clone().unwrap();
    let lead_ws = f.seeded.active.lead_workspace_id.clone();
    let s = sink(&w, &lead_ws, &lead_session);
    let status = block(s.handle(BridgePayload::FactoryTool {
        name: "factory_status".into(),
        arguments: json!({}),
    }));
    assert!(status.ok, "{status:?}");
    assert_eq!(
        status.data.as_ref().unwrap()["factory_id"],
        json!(f.seeded.active.id)
    );

    let created = block(s.handle(BridgePayload::FactoryTool {
        name: "task_create".into(),
        arguments: json!({ "title": "Added by the lead" }),
    }));
    assert!(created.ok, "{created:?}");
    let db = Database::open(&f.db_path).unwrap();
    let tasks = claudette::factory::state::list_tasks(&db, &f.seeded.active.id).unwrap();
    assert!(tasks.iter().any(|t| t.title == "Added by the lead"));
    // The board reloads.
    assert!(rx.try_iter().any(|e| matches!(
        e,
        Event::Factory(u) if matches!(*u, crate::backend::factory::FactoryUpdate::Changed { ref factory_id } if *factory_id == f.seeded.active.id)
    )));

    // A plain session's call is refused with a coded error.
    let plain = db.create_chat_session(&lead_ws).unwrap();
    let refused = block(
        sink(&w, &lead_ws, &plain.id).handle(BridgePayload::FactoryTool {
            name: "factory_status".into(),
            arguments: json!({}),
        }),
    );
    assert!(!refused.ok);
    assert!(refused.error.unwrap_or_default().contains("code"));
}

#[test]
fn a_reviewer_session_may_not_schedule() {
    let f = seeded();
    let (w, _rx) = worker(&f.db_path);
    let db = Database::open(&f.db_path).unwrap();
    let reviewer = db
        .list_factory_runs(&f.seeded.active.id)
        .unwrap()
        .into_iter()
        .find(|r| r.role_kind == RoleKind::Review && r.chat_session_id.is_some())
        .expect("the seed has a review run");
    let cs = reviewer.chat_session_id.clone().unwrap();
    let ws = reviewer.workspace_id.clone().unwrap_or_default();
    let out = block(sink(&w, &ws, &cs).handle(BridgePayload::CronList));
    assert!(!out.ok);
    assert_eq!(
        out.error.as_deref(),
        Some(claudette::factory::orchestration::SCHEDULING_REFUSED)
    );
}

// -------------------------------------------------------- notifications

#[test]
fn subagent_and_quiet_lead_notifications_are_suppressed() {
    use super::notifications::{
        FACTORY_SUBAGENT_NOTIFICATIONS_KEY, set_quiet_completion,
        should_suppress_completion_notification, should_suppress_session_notification_in,
    };
    let f = seeded();
    let db = Database::open(&f.db_path).unwrap();
    let runs = db.list_factory_runs(&f.seeded.active.id).unwrap();
    let worker_session = runs
        .iter()
        .find(|r| r.role_kind == RoleKind::Implement && r.chat_session_id.is_some())
        .and_then(|r| r.chat_session_id.clone())
        .expect("the seed has an implement run");
    let lead = f.seeded.active.lead_session_id.clone().unwrap();
    assert!(should_suppress_session_notification_in(
        &db,
        &worker_session
    ));
    assert!(!should_suppress_session_notification_in(&db, &lead));
    db.set_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY, "true")
        .unwrap();
    assert!(!should_suppress_session_notification_in(
        &db,
        &worker_session
    ));
    // A quiet lead wake's clean finish is not announced; its error is.
    assert!(should_suppress_completion_notification(
        &f.db_path, &lead, false, true
    ));
    assert!(!should_suppress_completion_notification(
        &f.db_path, &lead, true, true
    ));
    set_quiet_completion(&lead, true);
    set_quiet_completion(&lead, false);
}

// ------------------------------------------------------------ the hooks

/// The turn loop, Stop, the bridge and the send path call the factory the
/// way the desktop app's do.
#[test]
fn the_shell_calls_the_factory_hooks() {
    let turn = include_str!("../../turn.rs");
    for needle in [
        "orchestrator::TurnObserver::for_session(&chat_session_id)",
        "factory_turn.observe(&event);",
        "factory_turn.finish(w, &chat_session_id);",
        "orchestrator::wait_for_send(w, &chat_session_id).await;",
        "orch::on_user_stop(w, &chat_session_id).await;",
        "orch::not_the_owner(orch::on_user_stop(w, &chat_session_id)).await;",
        "orch::note_factory_session(info, chat_session_id);",
        "orch::release_on_owner_send(db, info, scheduled || !by_owner)",
        "let by_owner = send_is_the_owners(from_agent);",
        "orch::session_env_vars(info, chat_session_id)",
        "factory_info\n            .effective_level(Some(validated_level))",
    ] {
        assert!(turn.contains(needle), "turn.rs lacks {needle}");
    }
    // Stop waits and settles before it interrupts the agent.
    let stop = &turn[turn.find("pub async fn stop(").unwrap()..];
    assert!(stop.find("on_user_stop").unwrap() < stop.find("interrupt_turn").unwrap());

    let bridge = include_str!("../../mcp_bridge.rs");
    let dispatch = &bridge[bridge.find("async fn dispatch(&self").unwrap()..];
    assert!(
        dispatch.find("scheduling_refusal(").unwrap() < dispatch.find("match payload").unwrap(),
        "scheduling is refused before any payload is handled"
    );
    for needle in [
        "live::agent_tools::call(&self.worker, &self.chat_session_id, &name, arguments)",
        "live::agent_tools::list(&self.worker.db_path, &self.chat_session_id)",
        "live::proposals::propose(",
        "orchestrator::on_attention_prompt(w, &cs, attention);",
        "orchestrator::on_attention_cleared(w, &chat_session_id);",
        "review_approval_refusal(db, &cs)",
    ] {
        assert!(bridge.contains(needle), "mcp_bridge.rs lacks {needle}");
    }

    let backend = include_str!("../../mod.rs");
    assert!(backend.contains("factory::live::start(&worker);"));
}
