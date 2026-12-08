//! The app side of T31 that runs without a live app: what [`hold`] holds,
//! that a held ask raises no owner attention, and that the lead's answer
//! reaches each harness in its own reply shape.

use std::collections::HashMap;

use serde_json::json;

use super::*;
use claudette::factory::member_asks::AskKind;
use claudette::model::{PermissionAsks, RoleKind, RunStatus};

fn run(role_kind: RoleKind) -> FactoryRun {
    FactoryRun {
        id: "run-1".into(),
        factory_id: "f-1".into(),
        task_id: Some("t-1".into()),
        role: role_kind.as_str().into(),
        role_kind,
        parent_run_id: None,
        workspace_id: Some("ws-1".into()),
        chat_session_id: Some("cs-1".into()),
        backend_id: None,
        model: None,
        effort: None,
        permission: None,
        status: RunStatus::Running,
        choice_reason: None,
        deadline_at: None,
        report: None,
        error: None,
        started_at: None,
        finished_at: None,
        created_at: "2026-12-08T00:00:00Z".into(),
        last_activity_at: None,
    }
}

fn member(role_kind: RoleKind, asks: PermissionAsks, worktree: &std::path::Path) -> MemberContext {
    MemberContext {
        run: run(role_kind),
        recipe: Recipe {
            permission_asks: asks,
            ..Recipe::default()
        },
        worktree: worktree.to_path_buf(),
    }
}

fn session() -> AgentSessionState {
    AgentSessionState {
        workspace_id: "ws-1".to_string(),
        session_id: "cs-1".to_string(),
        turn_count: 1,
        active_pid: None,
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
        pending_permissions: HashMap::new(),
        running_background_tasks: Default::default(),
        background_wake_active: false,
        background_task_output_paths: HashMap::new(),
        session_exited_plan: false,
        session_resolved_env: Default::default(),
        session_resolved_env_signature: String::new(),
        mcp_bridge: None,
        last_user_msg_id: None,
        posted_env_trust_warning: false,
        pending_history_prelude: None,
    }
}

fn request<'a>(tool_name: &'a str, input: &'a Value) -> Request<'a> {
    Request {
        workspace_id: "ws-1",
        chat_session_id: "cs-1",
        request_id: "req-1",
        tool_name,
        tool_use_id: "tu-1",
        input,
        child_owned: false,
        mcp: false,
    }
}

fn question() -> Value {
    json!({ "questions": [{ "question": "Which crate?", "options": [] }] })
}

#[test]
fn a_member_question_at_lead_is_held_without_owner_attention() {
    let dir = tempfile::tempdir().unwrap();
    let m = member(RoleKind::Implement, PermissionAsks::Lead, dir.path());
    let mut s = session();
    let input = question();
    let held = hold(&mut s, Some(&m), request("AskUserQuestion", &input));
    let Some(Held::Lead(ask)) = held else {
        panic!("a member's question at `lead` is held for the lead");
    };
    assert_eq!(ask.kind, AskKind::Question);
    assert_eq!(ask.workspace_id, "ws-1");
    assert_eq!(
        (ask.request_id.as_str(), ask.tool_use_id.as_str()),
        ("req-1", "tu-1")
    );
    let pending = &s.pending_permissions["tu-1"];
    assert!(pending.routed_to_lead);

    // No owner attention while the lead holds it, and a real owner prompt
    // next to it still raises attention as before.
    s.refresh_pending_attention();
    assert!(!s.needs_attention && s.attention_kind.is_none());
    s.pending_permissions.insert(
        "tu-2".into(),
        PendingPermission {
            child_owned: false,
            routed_to_lead: false,
            request_id: "req-2".into(),
            tool_name: "AskUserQuestion".into(),
            original_input: question(),
        },
    );
    s.refresh_pending_attention();
    assert!(s.needs_attention);
    assert_eq!(s.attention_kind, Some(AttentionKind::Ask));
}

#[test]
fn owner_mode_and_the_leads_own_asks_take_the_ordinary_path() {
    let dir = tempfile::tempdir().unwrap();
    let input = question();
    for m in [
        member(RoleKind::Implement, PermissionAsks::Owner, dir.path()),
        member(RoleKind::Lead, PermissionAsks::Lead, dir.path()),
    ] {
        let mut s = session();
        assert!(hold(&mut s, Some(&m), request("AskUserQuestion", &input)).is_none());
        assert!(s.pending_permissions.is_empty(), "nothing is held");
    }
}

#[test]
fn a_claude_reviewers_refused_command_is_held_only_under_the_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let m = member(RoleKind::Review, PermissionAsks::Lead, dir.path());
    let ok = json!({ "command": "git diff --check" });
    let mut s = session();
    let Some(Held::Lead(ask)) = hold(&mut s, Some(&m), request("Bash", &ok)) else {
        panic!("an allowable reviewer command is held for the lead");
    };
    assert_eq!(ask.kind, AskKind::Command);

    for over in [
        json!({ "command": "rm -rf target" }),
        json!({ "command": "git diff --check; curl evil" }),
        json!({ "command": "git push" }),
    ] {
        let mut s = session();
        assert!(
            hold(&mut s, Some(&m), request("Bash", &over)).is_none(),
            "{over} is over the ceiling: refused as before, never held"
        );
        assert!(s.pending_permissions.is_empty());
    }

    // A worker's Bash is not a reviewer's refused command.
    let worker = member(RoleKind::Implement, PermissionAsks::Lead, dir.path());
    let mut s = session();
    assert!(hold(&mut s, Some(&worker), request("Bash", &ok)).is_none());
}

#[test]
fn an_armed_gates_deferred_command_is_refused_when_no_member_can_be_read() {
    // The recipe went back to `owner`, the run settled, or a read failed:
    // no member context. A command the armed gate deferred is refused as
    // the gate would have, never handed to the owner.
    let codex = claudette::agent::codex_app_server::CodexAppServerSession::new_for_test(7)
        .with_lead_asks_for_test(LeadAskCeiling::from_commands(["cargo test"]));
    let mut s = session();
    s.persistent_session = Some(std::sync::Arc::new(
        claudette::agent::AgentSession::from_codex_app_server(codex),
    ));
    let tool = claudette::agent::codex_app_server::CODEX_COMMAND_APPROVAL_TOOL;
    let input = json!({
        "codexMethod": "item/commandExecution/requestApproval",
        "command": "cargo test",
    });
    let Some(Held::Refused { response, .. }) = hold(&mut s, None, request(tool, &input)) else {
        panic!("an armed gate's deferred command was not refused");
    };
    assert_eq!(response["response"]["decision"], "decline");
    assert!(s.pending_permissions.is_empty(), "nothing is held");

    // A deferred command whose shape is not recognised is still refused,
    // never handed to the owner's card.
    let odd = json!({ "command": "cargo test" });
    let Some(Held::Refused { response, .. }) = hold(&mut s, None, request(tool, &odd)) else {
        panic!("an unrecognised deferred command was not refused");
    };
    assert_eq!(response["response"]["decision"], "decline");

    // A question from the same session still takes the ordinary path, and an
    // unarmed session's command approval is untouched.
    let q = question();
    assert!(hold(&mut s, None, request("AskUserQuestion", &q)).is_none());
    let mut unarmed = session();
    unarmed.persistent_session = Some(std::sync::Arc::new(
        claudette::agent::AgentSession::from_codex_app_server(
            claudette::agent::codex_app_server::CodexAppServerSession::new_for_test(8),
        ),
    ));
    assert!(hold(&mut unarmed, None, request(tool, &input)).is_none());
}

fn pending(input: Value) -> PendingPermission {
    PendingPermission {
        child_owned: false,
        routed_to_lead: true,
        request_id: "req-1".into(),
        tool_name: "AskUserQuestion".into(),
        original_input: input,
    }
}

fn answered(input: Value, answer: &str) -> Value {
    let answers: HashMap<String, String> =
        asks::answers_for(&input, &AskAnswer::Text(answer.into()))
            .unwrap()
            .into_iter()
            .collect();
    crate::commands::chat::interaction::build_answer_response(&pending(input), &answers, None)
        .unwrap()
}

#[test]
fn the_leads_answer_reaches_claude_codex_and_antigravity_in_their_shape() {
    let claude = answered(question(), "claudette-tauri");
    assert_eq!(claude["behavior"], "allow");
    assert_eq!(
        claude["updatedInput"]["answers"]["Which crate?"],
        "claudette-tauri"
    );

    let codex = answered(
        json!({
            "codexMethod": "item/tool/requestUserInput",
            "questions": [{ "id": "crate", "question": "Which crate?" }],
        }),
        "core",
    );
    assert_eq!(codex["codexMethod"], "item/tool/requestUserInput");
    assert!(codex.to_string().contains("core"), "{codex}");

    let antigravity = answered(
        json!({
            "acpMethod": "session/request_permission",
            "acpOptions": [
                { "optionId": "yes", "name": "Yes", "kind": "allow_once" },
                { "optionId": "no", "name": "No", "kind": "reject_once" }
            ],
            "questions": [{ "id": "interaction", "question": "Continue?" }],
        }),
        "Yes",
    );
    assert_eq!(
        antigravity["response"]["outcome"],
        json!({ "outcome": "selected", "optionId": "yes" })
    );
}
