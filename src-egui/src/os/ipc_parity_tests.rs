//! The CLI socket against its method list (frozen in
//! `contract_fixtures/ipc_methods.txt`):
//! every advertised method is served here, and each group round-trips
//! against a tempdir SQLite database.

use claudette::model::{Attachment, AttachmentOrigin, ChatMessage, ChatRole};
use serde_json::{Value, json};

use super::*;
use crate::backend::agent_runtime::{Pending, PromptKind, ReplyTo};

fn frozen_methods() -> Vec<String> {
    crate::contract_tests::names(crate::contract_tests::IPC_METHODS)
        .map(str::to_owned)
        .collect()
}

fn session(f: &Fixture) -> String {
    ok(call(
        f,
        "create_chat_session",
        json!({"workspace_id": "w1"}),
    ))["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn message(db: &Database, id: &str, session: &str, role: ChatRole, content: &str) {
    db.insert_chat_message(&ChatMessage {
        id: id.into(),
        workspace_id: "w1".into(),
        chat_session_id: session.into(),
        role,
        content: content.into(),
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
}

fn attachment(id: &str, message_id: &str, media: &str, data: Vec<u8>) -> Attachment {
    Attachment {
        id: id.into(),
        message_id: message_id.into(),
        filename: format!("{id}.dat"),
        media_type: media.into(),
        size_bytes: data.len() as i64,
        data,
        width: None,
        height: None,
        created_at: String::new(),
        origin: AttachmentOrigin::User,
        tool_use_id: None,
    }
}

fn open(f: &Fixture) -> Database {
    Database::open(&f.ctx.worker.db_path).unwrap()
}

#[test]
fn every_frozen_method_is_served_and_advertised() {
    let frozen = frozen_methods();
    assert!(frozen.len() > 40, "read {} methods", frozen.len());
    let caps = capabilities().methods;
    for m in &frozen {
        assert!(caps.contains(m), "{m} missing from capabilities");
        assert_ne!(route(m), Route::Unknown, "{m} has no route");
    }
}

#[test]
fn sessions_rename_archive_reset_and_clear_attention() {
    let f = fixture();
    let id = session(&f);
    assert_eq!(
        err(call(&f, "rename_chat_session", json!({"session_id": id}))),
        "missing name"
    );
    assert_eq!(
        err(call(
            &f,
            "rename_chat_session",
            json!({"session_id": id, "name": "  "})
        )),
        "Name cannot be empty"
    );
    let r = ok(call(
        &f,
        "rename_chat_session",
        json!({"chat_session_id": id, "name": "Plan the work"}),
    ));
    assert_eq!(r, json!({"ok": true}));
    assert_eq!(
        open(&f).get_chat_session(&id).unwrap().unwrap().name,
        "Plan the work"
    );
    assert!(f.events.try_iter().any(|e| matches!(
        e, Event::SessionRenamed { chat_session_id, name } if chat_session_id == id && name == "Plan the work"
    )));

    assert_eq!(
        ok(call(&f, "clear_attention", json!({"session_id": id}))),
        json!({"ok": true})
    );
    assert_eq!(
        ok(call(&f, "reset_agent_session", json!({"session_id": id}))),
        json!({"ok": true})
    );
    assert_eq!(
        err(call(&f, "reset_agent_session", json!({}))),
        "missing session_id"
    );

    // Archiving every active session leaves a fresh placeholder behind.
    let mut fresh = Value::Null;
    for s in open(&f)
        .list_chat_sessions_for_workspace("w1", false)
        .unwrap()
    {
        fresh = ok(call(
            &f,
            "archive_chat_session",
            json!({"session_id": s.id}),
        ));
    }
    assert!(
        fresh["id"].is_string(),
        "the last archive is replaced: {fresh}"
    );
    assert_ne!(fresh["id"], id.as_str());
    assert!(f.events.try_iter().any(|e| matches!(
        e,
        Event::SessionArchived {
            replacement: Some(_),
            ..
        }
    )));
    let again = session(&f);
    let none = ok(call(
        &f,
        "archive_chat_session",
        json!({"session_id": again, "autoReplace": false}),
    ));
    assert!(none.is_null());
    assert_eq!(
        err(call(
            &f,
            "archive_chat_session",
            json!({"session_id": "nope"})
        )),
        "Session not found"
    );
}

#[test]
fn session_directories_round_trip() {
    let f = fixture();
    let id = session(&f);
    let extra = f._dir.path().join("extra");
    std::fs::create_dir_all(&extra).unwrap();
    let path = extra.display().to_string();
    assert_eq!(
        ok(call(
            &f,
            "list_session_additional_dirs",
            json!({"session_id": id})
        )),
        json!([])
    );
    let added = ok(call(
        &f,
        "add_session_additional_dir",
        json!({"session_id": id, "path": path}),
    ));
    assert_eq!(added["already_present"], false);
    let listed = ok(call(
        &f,
        "list_session_additional_dirs",
        json!({"session_id": id}),
    ));
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert!(f.events.try_iter().any(|e| matches!(
        e, Event::SessionDirs { dirs, .. } if dirs.len() == 1
    )));
    let removed = ok(call(
        &f,
        "remove_session_additional_dir",
        json!({"session_id": id, "path": path}),
    ));
    assert!(removed["removed"].is_string());
    ok(call(
        &f,
        "add_session_additional_dir",
        json!({"session_id": id, "path": path}),
    ));
    assert_eq!(
        ok(call(
            &f,
            "clear_session_additional_dirs",
            json!({"session_id": id})
        )),
        json!(1)
    );
    assert_eq!(
        ok(call(
            &f,
            "list_session_additional_dirs",
            json!({"session_id": id})
        )),
        json!([])
    );
    assert_eq!(
        err(call(
            &f,
            "add_session_additional_dir",
            json!({"session_id": id})
        )),
        "missing path"
    );
}

#[test]
fn attachments_keep_the_inline_limits() {
    let f = fixture();
    let id = session(&f);
    let db = open(&f);
    message(&db, "m1", &id, ChatRole::User, "see files");
    db.insert_attachments_batch(&[
        attachment("small", "m1", "text/plain", b"hello".to_vec()),
        attachment("big", "m1", "text/plain", vec![b'x'; 20 * 1024]),
        attachment("png", "m1", "image/png", vec![1, 2, 3]),
    ])
    .unwrap();
    let list = ok(call(
        &f,
        "load_attachments_for_session",
        json!({"session_id": id}),
    ));
    let by = |name: &str| {
        list.as_array()
            .unwrap()
            .iter()
            .find(|a| a["id"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(by("small")["text_content"], "hello");
    assert!(
        by("big")["text_content"].is_null(),
        "over 16 KiB is not inlined"
    );
    assert!(by("png")["text_content"].is_null());
    let data = ok(call(
        &f,
        "load_attachment_data",
        json!({"attachmentId": "small"}),
    ));
    assert_eq!(data, json!(claudette::base64_encode(b"hello")));
    assert_eq!(
        err(call(
            &f,
            "load_attachment_data",
            json!({"attachment_id": "zzz"})
        )),
        "Attachment not found"
    );
    assert_eq!(
        err(call(&f, "load_attachment_data", json!({}))),
        "missing attachment_id"
    );
}

#[test]
fn snapshot_pages_and_lists_pending_controls() {
    let f = fixture();
    let id = session(&f);
    let db = open(&f);
    for i in 0..5 {
        message(
            &db,
            &format!("m{i}"),
            &id,
            ChatRole::User,
            &format!("hi {i}"),
        );
    }
    let snap = ok(call(
        &f,
        "get_chat_snapshot",
        json!({"session_id": id, "limit": 2}),
    ));
    assert_eq!(snap["messages"].as_array().unwrap().len(), 2);
    assert_eq!(snap["has_more"], true);
    assert_eq!(snap["total_count"], 5);
    assert_eq!(snap["pending_controls"], json!([]));
    f.ctx.worker.runtime.insert_pending(
        "t1".into(),
        Pending {
            chat_session_id: id.clone(),
            workspace_id: "w1".into(),
            tool_name: "AskUserQuestion".into(),
            input: json!({}),
            kind: PromptKind::Question,
            reply_to: ReplyTo::Mcp(tokio::sync::oneshot::channel().0),
        },
    );
    let snap = ok(call(&f, "get_chat_snapshot", json!({"session_id": id})));
    assert_eq!(snap["pending_controls"][0]["kind"], "ask_user_question");
    assert_eq!(
        err(call(&f, "get_chat_snapshot", json!({"session_id": "nope"}))),
        "Session not found"
    );
    assert_eq!(
        ok(call(&f, "load_completed_turns", json!({"session_id": id}))),
        json!([])
    );
    assert_eq!(
        ok(call(&f, "get_subagent_runs", json!({"session_id": id}))),
        json!([])
    );
}

#[test]
fn interactive_answers_are_validated() {
    let f = fixture();
    let id = session(&f);
    assert_eq!(
        err(call(&f, "submit_agent_answer", json!({"session_id": id}))),
        "missing tool_use_id"
    );
    assert_eq!(
        err(call(
            &f,
            "submit_agent_answer",
            json!({"session_id": id, "tool_use_id": "t"})
        )),
        "missing answers"
    );
    assert_eq!(
        err(call(
            &f,
            "submit_agent_answer",
            json!({"session_id": id, "tool_use_id": "t", "answers": {}})
        )),
        "No pending permission request for tool_use_id t (pending: [])"
    );
    assert_eq!(
        err(call(
            &f,
            "submit_plan_approval",
            json!({"session_id": id, "tool_use_id": "t"})
        )),
        "missing approved"
    );
    assert!(
        err(call(
            &f,
            "submit_agent_approval",
            json!({"session_id": id, "tool_use_id": "t", "approved": false})
        ))
        .starts_with("No pending permission request")
    );

    // A pending question is answered through its MCP channel.
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    f.ctx.worker.runtime.insert_pending(
        "q1".into(),
        Pending {
            chat_session_id: id.clone(),
            workspace_id: "w1".into(),
            tool_name: "AskUserQuestion".into(),
            input: json!({"questions": []}),
            kind: PromptKind::Question,
            reply_to: ReplyTo::Mcp(tx),
        },
    );
    assert_eq!(
        err(call(
            &f,
            "submit_plan_approval",
            json!({"session_id": id, "tool_use_id": "q1", "approved": false})
        )),
        "Pending tool for q1 is AskUserQuestion, not an approval request"
    );
    ok(call(
        &f,
        "submit_agent_answer",
        json!({"session_id": id, "tool_use_id": "q1", "answers": {"Proceed?": "yes"}}),
    ));
    assert_eq!(rx.try_recv().unwrap(), json!({"Proceed?": "yes"}));
    assert!(
        f.events
            .try_iter()
            .any(|e| matches!(e, Event::PromptResolved { .. }))
    );
}

#[test]
fn routines_round_trip() {
    let f = fixture();
    let id = session(&f);
    assert_eq!(
        err(call(
            &f,
            "routine.create",
            json!({"session_id": id, "prompt": "x"})
        )),
        "missing cron_expr"
    );
    assert_eq!(
        err(call(
            &f,
            "routine.create",
            json!({"cron": "0 9 * * *", "prompt": "x"})
        )),
        "session_id is required"
    );
    let made = ok(call(
        &f,
        "routine.create",
        json!({"session_id": id, "cron": "0 9 * * *", "prompt": "check", "name": "daily"}),
    ));
    assert_eq!(made["name"], "daily");
    assert!(made["human_schedule"].is_string());
    let task = made["id"].as_str().unwrap().to_string();
    let list = ok(call(&f, "routine.list", json!({})));
    assert_eq!(list.as_array().unwrap().len(), 1);

    let paused = ok(call(&f, "routine.pause", json!({"name": "daily"})));
    assert_eq!(paused["id"], task.as_str());
    let resumed = ok(call(&f, "routine.resume", json!({"id": task})));
    assert_eq!(resumed["id"], task.as_str());
    let updated = ok(call(
        &f,
        "routine.update",
        json!({"id": task, "kind": "cron", "session_id": id, "cron_expr": "0 10 * * *", "prompt": "check 2"}),
    ));
    assert_eq!(updated["prompt"], "check 2");
    assert_eq!(
        err(call(&f, "routine.run", json!({"id": "ghost"}))),
        "scheduled routine not found: ghost"
    );
    assert_eq!(
        err(call(&f, "routine.pause", json!({"id": "ghost"}))),
        "scheduled routine not found: ghost"
    );

    let wake = ok(call(
        &f,
        "schedule_wakeup",
        json!({"chat_session_id": id, "delay_seconds": 60, "prompt": "later", "reason": "r"}),
    ));
    assert_eq!(wake["reason"], "r");
    assert_eq!(
        err(call(
            &f,
            "schedule_wakeup",
            json!({"session_id": id, "prompt": "p"})
        )),
        "delay_seconds or fire_at is required"
    );
    assert_eq!(
        err(call(
            &f,
            "schedule_wakeup",
            json!({"session_id": id, "prompt": "p", "delay_seconds": 0})
        )),
        "delay_seconds must be positive"
    );
    assert_eq!(
        ok(call(&f, "routine.delete", json!({"id": task}))),
        json!({"deleted": 1})
    );
    assert!(
        f.events
            .try_iter()
            .any(|e| matches!(e, Event::Scheduler(_)))
    );
}

#[test]
fn child_runs_start_update_poll_finish() {
    let f = fixture();
    let id = session(&f);
    let auth = super::super::ipc_child_runs::registry()
        .identity_for(&id)
        .child_auth()
        .to_string();
    let started = ok(call(
        &f,
        "child_run.start",
        json!({"child_auth": auth, "command": "sleep 1", "pid": std::process::id(), "name": "job"}),
    ));
    let run = started["id"].as_str().unwrap().to_string();
    assert!(started["log_path"].is_string());
    ok(call(
        &f,
        "child_run.update",
        json!({"child_auth": auth, "id": run, "summary": "halfway"}),
    ));
    assert_eq!(
        ok(call(
            &f,
            "child_run.poll",
            json!({"child_auth": auth, "id": run})
        )),
        json!({"stop_requested": false})
    );
    ok(call(
        &f,
        "child_run.finish",
        json!({"child_auth": auth, "id": run, "status": "completed", "exit_code": 0}),
    ));
    let rows = open(&f).list_child_runs(&id).unwrap();
    assert_eq!(rows[0].summary.as_deref(), Some("halfway"));
    assert_eq!(
        err(call(
            &f,
            "child_run.poll",
            json!({"child_auth": "bad", "id": run})
        )),
        "child_run: invalid credential"
    );
    assert!(err(call(&f, "child_run.start", json!({}))).starts_with("child_run: invalid params"));
}

#[test]
fn documents_refuse_bad_params_like_the_cli_expects() {
    let f = fixture();
    // Unknown fields are refused (the params deny them), as a JSON body.
    let e = err(call(
        &f,
        "doc.publish",
        json!({"html": "<p>x</p>", "bogus": 1}),
    ));
    assert!(e.contains("\"params\"") || e.contains("bogus"), "{e}");
    let e = err(call(&f, "doc.meta", json!({})));
    assert!(e.contains("params"), "{e}");
}

/// An env provider asked for from the CLI runs the worktree's files, so it
/// doesn't start while another window replaces them.
#[test]
fn a_plugin_does_not_run_in_a_worktree_whose_files_are_replaced() {
    let f = fixture();
    let db_path = f.ctx.worker.db_path.clone();
    let rows = open(&f).list_workspaces().unwrap();
    let worktree = rows[0].worktree_path.clone().unwrap();
    let hold = || claudette::code_trust::in_use::in_use_blocking(&db_path, worktree.as_ref());
    drop(hold().unwrap());
    let locks = std::fs::read_dir(db_path.with_file_name("worktree-locks")).unwrap();
    let lock = locks.map(|e| e.unwrap().path()).next().unwrap();
    let replacing = std::fs::File::open(lock).unwrap();
    replacing.lock().unwrap();
    let params = json!({"plugin": "nope", "operation": "x", "workspace_id": "w1"});
    rt().block_on(async {
        let mut answer = Box::pin(ipc_plugins::dispatch(&f.ctx, "plugin.invoke", &params));
        let early = std::time::Duration::from_millis(500);
        assert!(tokio::time::timeout(early, &mut answer).await.is_err());
        replacing.unlock().unwrap();
        assert!(answer.await.unwrap().is_err());
    });
}

#[test]
fn plugins_and_scm_detect_provider() {
    let f = fixture();
    let list = ok(call(&f, "plugin.list", json!({})));
    let rows = list.as_array().expect("an array");
    for r in rows {
        for key in ["name", "kind", "operations", "cli_available", "enabled"] {
            assert!(r.get(key).is_some(), "{key}");
        }
    }
    assert_eq!(
        err(call(&f, "plugin.invoke", json!({"operation": "x"}))),
        "missing plugin"
    );
    assert_eq!(
        err(call(
            &f,
            "plugin.invoke",
            json!({"plugin": "p", "operation": "x", "workspace_id": "nope"})
        )),
        "workspace not found: nope"
    );
    assert_eq!(
        err(call(&f, "scm.detect_provider", json!({}))),
        "missing repo_id"
    );
    assert_eq!(
        err(call(&f, "scm.detect_provider", json!({"repo_id": "zzz"}))),
        "repository not found"
    );
    // A manual override wins without touching git.
    open(&f)
        .set_app_setting("repo:r1:scm_provider", "github")
        .unwrap();
    assert_eq!(
        ok(call(&f, "scm.detect_provider", json!({"repo_id": "r1"}))),
        json!({"provider": "github", "source": "manual"})
    );
    open(&f)
        .set_app_setting("repo:r1:scm_provider", "")
        .unwrap();
    // The repo path does not exist: no remote, no provider.
    assert_eq!(
        ok(call(&f, "scm.detect_provider", json!({"repo_id": "r1"}))),
        json!({"provider": null, "source": "auto"})
    );
}

#[test]
fn bulk_delete_only_removes_archived_rows() {
    let f = fixture();
    let db = open(&f);
    let mut gone = crate::os::fixtures::workspace("w2", "r1", "two");
    gone.status = claudette::model::WorkspaceStatus::Archived;
    gone.worktree_path = None;
    db.insert_workspace(&gone).unwrap();
    drop(db);
    assert_eq!(
        err(call(&f, "delete_workspaces_bulk", json!({}))),
        "missing `ids`"
    );
    let r = ok(call(
        &f,
        "delete_workspaces_bulk",
        json!({"ids": ["w2", "w1", "ghost"]}),
    ));
    assert_eq!(r["deleted"], json!(["w2"]));
    assert_eq!(r["cancelled"], json!([]));
    let failed = r["failed"].as_array().unwrap();
    assert_eq!(failed.len(), 2);
    assert_eq!(failed[0]["error"], "workspace no longer archived");
    let ids: Vec<String> = open(&f)
        .list_workspaces()
        .unwrap()
        .into_iter()
        .map(|w| w.id)
        .collect();
    assert_eq!(ids, vec!["w1".to_string()]);
}

#[test]
fn steer_needs_a_running_turn() {
    let f = fixture();
    let id = session(&f);
    assert_eq!(
        err(call(
            &f,
            "steer_queued_chat_message",
            json!({"session_id": id})
        )),
        "missing content"
    );
    // The fixture workspace has a worktree row but no live agent.
    assert_eq!(
        err(call(
            &f,
            "steer_queued_chat_message",
            json!({"session_id": id, "content": "go"})
        )),
        "No active local Claude session for this chat"
    );
    assert_eq!(
        err(call(
            &f,
            "stop_agent_background_task",
            json!({"session_id": id, "task_id": "t"})
        )),
        "Agent session is not running"
    );
    let _: Value = ok(call(
        &f,
        "resolve_subagent_model",
        json!({"session_id": id}),
    ));
}

/// `child_run.*` authenticates a credential the agent was spawned with, so
/// every agent spawn must carry its chat's identity from the shared registry.
#[test]
fn agent_spawns_carry_the_child_run_identity() {
    let turn = include_str!("../backend/turn.rs");
    assert!(turn.contains("ipc_child_runs::registry().identity_for(chat_session_id)"));
    assert!(turn.contains("agent_identity: Some(&identity)"));
    let rt = include_str!("../backend/agent_runtime.rs");
    assert!(!rt.contains("agent_identity: None"));
    let a = child_run_registry().identity_for("chat-a");
    assert!(a == child_run_registry().identity_for("chat-a"));
    assert!(a != child_run_registry().identity_for("chat-b"));
}

fn child_run_registry() -> &'static claudette::child_run::ChildAuthRegistry {
    super::super::ipc_child_runs::registry()
}
