use std::collections::HashMap;
use std::sync::{Arc, Mutex, mpsc::Receiver};

use super::*;
use crate::backend::{Emitter, TurnOptions, agent_runtime};

/// Runs `cmd` for a machine that is not connected. The worker's database
/// does not exist, so touching it fails the test.
fn run(cmd: Command) -> (Option<Command>, Receiver<Event>) {
    let (emitter, rx) = Emitter::test_pair();
    let worker = Worker {
        db_path: "/nonexistent/claudette.db".into(),
        emitter,
        running: Arc::new(Mutex::new(HashMap::new())),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let left = rt.block_on(intercept(&worker, cmd));
    (left, rx)
}

fn send(cs: &str) -> Command {
    Command::SendMessage {
        workspace_id: ids::tag("route", "ws"),
        chat_session_id: cs.into(),
        prompt: "hello".into(),
        options: TurnOptions::default(),
        attachments: vec![],
        from_agent: false,
        cli: Default::default(),
        queue_id: None,
    }
}

#[test]
fn local_commands_pass_and_paired_ones_never_do() {
    let load = |id: &str| Command::LoadSessions {
        workspace_id: id.into(),
    };
    assert!(run(load("ws")).0.is_some());
    let ws = ids::tag("route", "ws");
    let worktree = ids::tag("route", "/tmp/x");
    for cmd in [
        load(&ws),
        Command::GitFileOp {
            workspace_id: ws.clone(),
            worktree: worktree.clone(),
            paths: vec!["a".into()],
            op: crate::backend::GitOp::Stage,
        },
        Command::CreateTerminalTab {
            workspace_id: ws.clone(),
        },
        Command::OpenInTerminal {
            worktree: worktree.clone(),
        },
        Command::OpenPath { path: worktree },
        Command::Lifecycle(LifecycleCmd::Delete {
            workspace_id: ws.clone(),
        }),
        Command::ResetSession(ids::tag("route", "cs")),
        Command::Review(ReviewCmd::Start(Box::new(ReviewRequest {
            repo_id: ids::tag("route", "r"),
            number: 7,
            ..ReviewRequest::default()
        }))),
        Command::Review(ReviewCmd::LoadSettings {
            repo_id: ids::tag("route", "r"),
            generation: 1,
        }),
        Command::Trust(TrustCmd::LoadHead {
            workspace_id: ws.clone(),
        }),
        Command::Trust(TrustCmd::Allow {
            workspace_id: ws.clone(),
            head_sha: "a".into(),
        }),
    ] {
        assert!(run(cmd.clone()).0.is_none(), "{cmd:?}");
    }
}

/// Views wait for these: a missing answer would load forever.
#[test]
fn reads_without_a_paired_form_are_answered() {
    let ws = ids::tag("route", "ws");
    let (_, rx) = run(Command::ReadFile {
        known: None,
        request: 7,
        workspace_id: ws.clone(),
        worktree: ids::tag("route", "/w"),
        path: "a.rs".into(),
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Event::FileContent {
            request: 7,
            result: Err(_),
            ..
        })
    ));
    let (_, rx) = run(Command::LoadChanges {
        workspace_id: ws,
        history: None,
    });
    assert!(matches!(
        rx.try_recv(),
        Ok(Event::Changes { result: Err(_), .. })
    ));
}

/// Never sent is a failure, which gives the draft back.
#[test]
fn a_send_that_never_left_fails_at_once() {
    let cs = ids::tag("route-send", "cs");
    let (_, rx) = run(send(&cs));
    let Ok(Event::Turn {
        chat_session_id,
        update: TurnUpdate::Finished { error: Some(_), .. },
    }) = rx.try_recv()
    else {
        panic!("the turn must fail")
    };
    assert_eq!(chat_session_id, cs);
    assert!(!track::state().sending.contains(&cs));
}

fn info(tool: &str, input: Value) -> PromptInfo {
    prompt(&json!({"tool_name": tool, "tool_use_id": "id1", "input": input})).unwrap()
}

#[test]
fn an_answer_matches_its_prompt() {
    let bash = info("Bash", json!({"command": "date"}));
    let allow = Reply::Permission(PermissionChoice::AllowOnce);
    let (method, params) = answer("cs", &bash, &allow).unwrap();
    assert_eq!(method, "submit_agent_approval");
    assert_eq!(
        params,
        json!({"chat_session_id": "cs", "tool_use_id": "id1", "approved": true})
    );
    assert!(answer("cs", &bash, &Reply::Answers(Default::default())).is_none());
    let question = info(
        "AskUserQuestion",
        json!({"questions": [{"question": "Why?", "options": []}]}),
    );
    let reply = Reply::Answers([("Why?".into(), "Test".into())].into());
    let (method, params) = answer("cs", &question, &reply).unwrap();
    assert_eq!(method, "submit_agent_answer");
    assert_eq!(params["answers"]["Why?"], "Test");
}

#[test]
fn paired_decisions_preserve_feedback_and_exact_provider_ids() {
    let plan = info("ExitPlanMode", json!({"plan": "x"}));
    let reply = Reply::Plan {
        approved: false,
        accept_edits: true,
        feedback: Some("revise".into()),
    };
    let (method, params) = answer("cs", &plan, &reply).unwrap();
    assert_eq!(method, "submit_plan_approval");
    assert_eq!(params["reason"], "revise");
    assert_eq!(params["approved"], false);
    assert_eq!(params["accept_edits"], false);
    let acp = info(
        "CodexCommandApproval",
        json!({"acpMethod": "session/request_permission", "acpOptions": [
            {"kind": "allow_always", "optionId": "permanent:4"},
            {"kind": "reject_once", "optionId": "no:1"}]}),
    );
    let choice = |c| answer("cs", &acp, &Reply::Permission(c));
    assert!(choice(PermissionChoice::AllowOnce).is_none());
    assert_eq!(
        choice(PermissionChoice::AlwaysAllow).unwrap().1["option_id"],
        "permanent:4"
    );
    assert_eq!(
        choice(PermissionChoice::Deny).unwrap().1["option_id"],
        "no:1"
    );
}

/// A question this window missed comes back; a control that a live event
/// raised or settled meanwhile wins over the older snapshot.
#[test]
fn a_snapshot_recovers_prompts_without_reviving_finished_ones() {
    let (emitter, rx) = Emitter::test_pair();
    let worker = Worker {
        db_path: "/nonexistent/claudette.db".into(),
        emitter,
        running: Arc::new(Mutex::new(HashMap::new())),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    };
    let host = host(&worker, "route-snap");
    let (cs, ws) = (ids::tag("route-snap", "cs"), ids::tag("route-snap", "ws"));
    let question = info(
        "AskUserQuestion",
        json!({"questions": [{"question": "Why?", "options": []}]}),
    );
    let asked = Instant::now();
    let mut live = info("Bash", json!({"command": "date"}));
    live.tool_use_id = "live".into();
    track::state().prompt(&cs, &live);
    let running = Some(AgentStatus::Running);
    host.catch_up(
        cs.clone(),
        ws.clone(),
        asked,
        running.clone(),
        vec![question.clone()],
    );
    let events: Vec<Event> = rx.try_iter().collect();
    assert!(matches!(
        &events[..],
        [Event::TurnStarted { .. }, Event::Prompt { .. }]
    ));
    assert!(track::state().pending(&cs, "live").is_some());
    // The turn ends. The history read that follows still says it runs.
    track::state().prompts.remove(&cs);
    track::state().ended.insert(cs.clone(), Instant::now());
    let asked = Instant::now();
    host.catch_up(cs.clone(), ws.clone(), asked, running.clone(), vec![]);
    host.catch_up(
        cs.clone(),
        ws.clone(),
        asked,
        running.clone(),
        vec![question],
    );
    assert_eq!(rx.try_iter().count(), 0);
    // After lost events the host's word is all there is.
    track::state().doubt("route-snap");
    host.catch_up(cs, ws, asked, running, vec![]);
    assert!(matches!(rx.try_recv(), Ok(Event::TurnStarted { .. })));
}

#[test]
fn changes_accept_hosts_with_and_without_commits() {
    let mut v = json!({"merge_base": "abc", "staged_files": null, "files": [
        {"path": "a.rs", "status": "Modified"}]});
    let old = changes(v.clone()).unwrap();
    assert_eq!(old.files.len(), 1);
    assert!(old.history.is_none());
    v["commits"] = json!([]);
    assert!(changes(v).unwrap().history.is_none());
    assert!(changes(json!({})).is_err());
}
