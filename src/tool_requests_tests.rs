use serde_json::json;

use super::*;
use crate::db::test_support::{make_chat_msg, setup_db_with_workspace};
use crate::model::ChatRole;
use crate::permissions::tools_for_level;

fn ctx(tools: &[String]) -> ToolRequestContext<'_> {
    ToolRequestContext {
        allowed_tools: tools,
        plan_mode: false,
        exited_plan: false,
        can_ask: true,
    }
}

fn behavior(decision: &ToolRequestDecision) -> &str {
    match decision {
        ToolRequestDecision::Answer(response) => response["behavior"].as_str().unwrap(),
        ToolRequestDecision::AskUser => "ask",
    }
}

#[test]
fn only_standard_asks() {
    for (level, want) in [
        ("standard", "ask"),
        ("full", "allow"),
        ("readonly", "deny"),
        ("review", "deny"),
        ("unknown", "deny"),
    ] {
        let tools = tools_for_level(level);
        for (tool, input) in [
            ("Bash", json!({ "command": "git push" })),
            ("mcp__db__query", json!({ "sql": "select 1" })),
        ] {
            assert_eq!(
                behavior(&decide(ctx(&tools), tool, &input)),
                want,
                "{level} {tool}"
            );
        }
    }
    assert_eq!(behavior(&decide(ctx(&[]), "Edit", &json!({}))), "deny");
}

#[test]
fn standard_denies_when_nobody_can_answer() {
    let tools = tools_for_level("standard");
    let context = ToolRequestContext {
        can_ask: false,
        ..ctx(&tools)
    };
    let input = json!({ "command": "ls" });
    assert_eq!(behavior(&decide(context, "Bash", &input)), "deny");
}

#[test]
fn standard_denies_in_plan_mode_until_the_plan_is_presented() {
    let tools = tools_for_level("standard");
    let input = json!({ "command": "ls" });
    for (exited_plan, want) in [(false, "deny"), (true, "ask")] {
        let context = ToolRequestContext {
            plan_mode: true,
            exited_plan,
            ..ctx(&tools)
        };
        assert_eq!(behavior(&decide(context, "Bash", &input)), want);
    }
}

#[test]
fn a_bash_request_without_a_command_is_not_put_to_the_user() {
    let tools = tools_for_level("standard");
    for input in [
        json!({}),
        json!({ "command": " " }),
        json!({ "command": 1 }),
    ] {
        assert_eq!(behavior(&decide(ctx(&tools), "Bash", &input)), "deny");
    }
}

#[test]
fn a_denial_carries_the_reason_and_no_plan_wording() {
    let with = denied_response("Bash", Some(" use make "));
    assert_eq!(with["behavior"], "deny");
    assert_eq!(
        with["message"],
        "This Bash request was not approved: use make"
    );
    let without = denied_response("Bash", Some("  "));
    let message = without["message"].as_str().unwrap();
    assert!(message.starts_with("The user declined this Bash request."));
    assert!(!message.contains("plan") && !message.contains("posted"));
}

#[test]
fn a_routine_prompt_cannot_ask_until_a_person_writes_again() {
    let db = setup_db_with_workspace();
    let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    let send = |id: &str, at: &str, role: ChatRole, task: Option<&str>| {
        let mut msg = make_chat_msg(&db, id, "w1", role, "hi");
        msg.created_at = at.into();
        msg.scheduled_task_id = task.map(Into::into);
        db.insert_chat_message(&msg).unwrap();
    };
    assert!(session_can_ask(&db, &chat).unwrap());
    send("1", "2026-01-01T00:00:01Z", ChatRole::User, None);
    assert!(session_can_ask(&db, &chat).unwrap());
    send("2", "2026-01-01T00:00:02Z", ChatRole::User, Some("task"));
    send("3", "2026-01-01T00:00:03Z", ChatRole::Assistant, None);
    assert!(!session_can_ask(&db, &chat).unwrap());
    send("4", "2026-01-01T00:00:04Z", ChatRole::User, None);
    assert!(session_can_ask(&db, &chat).unwrap());
}

#[test]
fn an_unreadable_database_cannot_ask() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!can_ask(dir.path(), "chat"));
}
