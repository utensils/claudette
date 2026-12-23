use serde_json::json;

use super::*;

fn stream(cs: &str, event: Value) -> Value {
    json!({"workspace_id": "ws", "chat_session_id": cs, "event": event})
}

fn delta(text: &str) -> Value {
    json!({"Stream": {"type": "stream_event", "event": {"type": "content_block_delta",
        "index": 0, "delta": {"type": "text_delta", "text": text}}}})
}

/// The track is shared by the process: every test uses its own machine.
fn updates(events: Vec<Event>) -> Vec<TurnUpdate> {
    events
        .into_iter()
        .filter_map(|e| match e {
            Event::Turn { update, .. } => Some(update),
            _ => None,
        })
        .collect()
}

#[test]
fn streams_read_text_tools_results_and_exits() {
    let mut f = Feed::new("feed-stream");
    let one = |f: &mut Feed, event| updates(f.translate("agent-stream", stream("c", event)));
    assert!(matches!(&one(&mut f, delta("hi"))[..], [TurnUpdate::TextDelta(t)] if t == "hi"));
    // Tool input is matched to its call by content block.
    let start = json!({"Stream": {"type": "stream_event", "event": {"type": "content_block_start",
        "index": 1, "content_block": {"type": "tool_use", "id": "t1", "name": "Bash"}}}});
    assert!(
        matches!(&one(&mut f, start)[..], [TurnUpdate::ToolStart { id, name }] if id == "t1" && name == "Bash")
    );
    let input = json!({"Stream": {"type": "stream_event", "event": {"type": "content_block_delta",
        "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{}"}}}});
    assert!(
        matches!(&one(&mut f, input)[..], [TurnUpdate::ToolInputDelta { id, .. }] if id == "t1")
    );
    // The completed message, before any result.
    let whole = json!({"Stream": {"type": "assistant",
        "message": {"content": [{"type": "text", "text": "Ready"}]}}});
    assert!(
        matches!(&one(&mut f, whole)[..], [TurnUpdate::AssistantPersisted(m)] if m.content == "Ready")
    );
    let result = json!({"Stream": {"type": "result", "subtype": "success"}});
    assert!(matches!(
        &one(&mut f, result)[..],
        [TurnUpdate::Finished { error: None, .. }]
    ));
    let exited = json!({"ProcessExited": 1});
    assert!(matches!(
        &one(&mut f, exited)[..],
        [TurnUpdate::Finished { error: Some(_), .. }]
    ));
    assert!(one(&mut f, json!({"Stderr": "x"})).is_empty());
}

#[test]
fn every_event_carries_its_machine() {
    let mut f = Feed::new("feed-scope");
    let out = f.translate("agent-stream", stream("c", delta("x")));
    let [
        Event::Turn {
            chat_session_id, ..
        },
    ] = &out[..]
    else {
        panic!("a delta is a turn update")
    };
    assert_eq!(ids::split(chat_session_id), Some(("feed-scope", "c")));
    // Older servers name the chat `session_id`.
    let old = json!({"session_id": "c", "event": delta("x")});
    assert_eq!(f.translate("agent-stream", old).len(), 1);
    let row = json!({"id": "ws", "repository_id": "r", "name": "n", "branch_name": "b",
        "worktree_path": "/tmp/n", "status": "Active", "agent_status": "Idle",
        "status_line": "", "created_at": ""});
    let out = f.translate(
        "workspaces-changed",
        json!({"kind": "created", "workspace_id": "ws", "workspace": row}),
    );
    let [Event::Remote(update)] = &out[..] else {
        panic!("a new row is a workspace change")
    };
    let RemoteUpdate::Workspace(WorkspaceChange::Row {
        workspace,
        select: false,
    }) = &**update
    else {
        panic!("someone else's workspace must not take the selection")
    };
    for id in [
        &workspace.id,
        &workspace.repository_id,
        workspace.worktree_path.as_ref().unwrap(),
    ] {
        assert!(ids::on(id, "feed-scope"), "{id}");
    }
}

fn payload() -> Value {
    json!({"chat_session_id": "cs", "workspace_id": "ws", "tool_use_id": "id1",
        "tool_name": "Bash", "input": {"command": "date"}})
}

#[test]
fn prompts_skip_children_bad_payloads_and_repeats() {
    let mut f = Feed::new("feed-prompts");
    let name = "agent-permission-prompt";
    for (key, value) in [
        ("child_owned", json!(true)),
        ("tool_use_id", json!("")),
        ("tool_name", json!("AskUserQuestion")),
        ("input", Value::Null),
    ] {
        let mut p = payload();
        p[key] = value;
        assert!(f.translate(name, p).is_empty(), "{key}");
    }
    assert!(matches!(
        &f.translate(name, payload())[..],
        [Event::Prompt { prompt, .. }] if prompt.kind == PromptKind::Permission
    ));
    assert!(f.translate(name, payload()).is_empty(), "already showing");
    // The same ids on another machine are another prompt.
    assert_eq!(
        Feed::new("feed-prompts-2").translate(name, payload()).len(),
        1
    );
    // Answered on the other machine: its tool result clears the card here.
    let answered = json!({"Stream": {"type": "user", "message": {"role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "id1", "content": "ok"}]}}});
    let out = f.translate("agent-stream", stream("cs", answered));
    assert!(matches!(&out[0], Event::PromptResolved { tool_use_id, .. } if tool_use_id == "id1"));
}

#[test]
fn a_finished_turn_clears_its_prompts() {
    let mut f = Feed::new("feed-finish");
    f.translate("agent-permission-prompt", payload());
    let out = f.translate(
        "agent-stream",
        stream(
            "cs",
            json!({"Stream": {"type": "result", "subtype": "success"}}),
        ),
    );
    assert!(matches!(
        &out[..],
        [
            Event::PromptResolved { .. },
            Event::Turn { .. },
            Event::Remote(_)
        ]
    ));
}

/// The reply to our own send puts the message in the transcript first.
#[test]
fn our_own_send_starts_when_it_is_confirmed() {
    let mut f = Feed::new("feed-sending");
    let cs = ids::tag("feed-sending", "cs");
    let started = json!({"chatSessionId": "cs", "workspaceId": "ws"});
    track::state().sending.insert(cs.clone());
    assert!(f.translate("chat-turn-started", started.clone()).is_empty());
    track::state().sending.remove(&cs);
    assert!(matches!(
        &f.translate("chat-turn-started", started)[..],
        [Event::TurnStarted { .. }]
    ));
}

#[test]
fn dropped_events_resync_the_machine() {
    let out = Feed::new("feed-drop").translate(EVENTS_DROPPED_EVENT, Value::Null);
    assert!(matches!(
        &out[..],
        [Event::Remote(u)] if matches!(&**u, RemoteUpdate::Resync(id) if id == "feed-drop")
    ));
}

#[test]
fn turn_settings_and_invalidated_runs_reach_the_tagged_chat() {
    let mut f = Feed::new("feed-settings");
    let settings = json!({
        "workspaceId": "ws", "chatSessionId": "c", "model": "opus", "backendId": "anthropic",
        "fastMode": false, "thinkingEnabled": true, "planMode": true, "effort": null,
        "chromeEnabled": false, "disable1mContext": false,
    });
    let chat = ids::tag("feed-settings", "c");
    let got = f.translate("chat-turn-settings", settings);
    let [Event::Remote(update)] = &got[..] else {
        panic!("{got:?}")
    };
    let RemoteUpdate::TurnSettings(t) = update.as_ref() else {
        panic!("{update:?}")
    };
    assert_eq!(t.chat_session_id, chat);
    assert_eq!(t.model.as_deref(), Some("opus"));
    assert!(t.plan_mode && t.thinking_enabled && !t.fast_mode);

    let got = f.translate("subagent-runs-invalidated", json!({"session_id": "c"}));
    let [Event::Remote(update)] = &got[..] else {
        panic!("{got:?}")
    };
    assert!(matches!(update.as_ref(), RemoteUpdate::AgentsChanged(cs) if *cs == chat));
}

/// A paired review's state is shown under its machine's ids.
#[test]
fn a_paired_review_link_is_scoped_to_its_machine() {
    let mut f = Feed::new("feed-review");
    let link = json!({
        "workspace_id": "ws", "repo_id": "r", "kind": "pr", "number": 7, "url": "u",
        "title": "t", "created_at": "", "review_run": {
            "chat_session_id": "c", "state": "running", "head_sha": "a", "started_at": "",
            "ended_at": null,
        },
    });
    let events = f.translate("workspace-scm-link-updated", link);
    let [Event::Review(update)] = &events[..] else {
        panic!("{events:?}");
    };
    let ReviewUpdate::Link(link) = update.as_ref() else {
        panic!("{update:?}");
    };
    let tag = |raw| ids::tag("feed-review", raw);
    assert_eq!((&link.workspace_id, &link.repo_id), (&tag("ws"), &tag("r")));
    let run = link.review_run.as_ref().unwrap();
    assert_eq!(run.chat_session_id, tag("c"));
}
