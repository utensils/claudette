use super::*;
use serde_json::json;

fn pending(tool_use_id: &str, tool_name: &str, input: Value) -> LivePending {
    LivePending {
        tool_use_id: tool_use_id.into(),
        tool_name: tool_name.into(),
        input,
    }
}

fn session(chat: &str, ws: &str, running: bool, pending: Vec<LivePending>) -> LiveSession {
    LiveSession {
        chat_session_id: chat.into(),
        workspace_id: ws.into(),
        running,
        pending,
    }
}

#[test]
fn kinds_map_to_their_answer_rpcs() {
    assert_eq!(
        ItemKind::of_tool("AskUserQuestion").answer_method(),
        "submit_agent_answer"
    );
    assert_eq!(
        ItemKind::of_tool("ExitPlanMode").answer_method(),
        "submit_plan_approval"
    );
    assert_eq!(
        ItemKind::of_tool("codex_request_command_approval").answer_method(),
        "submit_agent_approval"
    );
}

#[test]
fn questions_keep_text_options_and_descriptions() {
    let input = json!({"questions": [
        {"question": "Which DB?", "header": "DB", "multiSelect": true,
         "options": [{"label": "SQLite", "description": "local"}, {"label": "PG"}]},
        {"header": "no question text"}
    ]});
    let qs = questions_of(&input);
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0].question, "Which DB?");
    assert!(qs[0].multi_select);
    assert_eq!(qs[0].options[0].description.as_deref(), Some("local"));
    assert_eq!(qs[0].options[1].description, None);
}

#[test]
fn plan_steps_are_counted_from_numbered_or_checklist_items() {
    assert_eq!(
        plan_step_count("# Plan\n1. a\n2. b\n   - detail\n10) c\n"),
        Some(3)
    );
    assert_eq!(plan_step_count("- [ ] a\n- [x] b\n"), Some(2));
    assert_eq!(plan_step_count("Just prose. 2024 was a year."), None);
}

#[test]
fn plan_file_path_is_found_in_the_input_or_the_text() {
    assert_eq!(
        plan_file_path(&json!({"planFilePath": "/p/.claude/plans/a.md"})).as_deref(),
        Some("/p/.claude/plans/a.md")
    );
    assert_eq!(
        plan_file_path(&json!({"plan": "Saved to /Users/me/.claude/plans/x-y.md."})).as_deref(),
        Some("/Users/me/.claude/plans/x-y.md")
    );
    assert_eq!(plan_file_path(&json!({"plan": "no file"})), None);
}

/// The user approves all of it, so a permission prompt is never cut.
#[test]
fn a_permission_prompt_shows_the_whole_request() {
    let long = format!("echo {} && rm -rf ~/x", "a".repeat(400));
    assert_eq!(
        permission_request("Bash", &json!({ "command": long, "description": "tidy" })),
        Some(long)
    );
    assert_eq!(permission_request("Bash", &json!({ "url": "x" })), None);
    let shown = permission_request(
        "mcp__db__query",
        &json!({ "path": "main.db", "sql": "DROP TABLE t", "subagent_run_id": "run-1" }),
    )
    .unwrap();
    assert!(shown.contains("DROP TABLE t") && shown.contains("main.db"));
    assert!(!shown.contains("subagent_run_id"));
    assert_eq!(permission_request("mcp__x__y", &json!({})), None);
    // Keys the agent chose do not make a Claude tool a Codex or ACP request.
    for key in ["codexMethod", "acpMethod"] {
        let shown = permission_request(
            "mcp__db__query",
            &json!({ "path": "p", "sql": "DROP", key: "x" }),
        );
        assert!(shown.unwrap().contains("DROP"));
    }
    let acp = json!({ "acpMethod": "m", "command": "git push", "cwd": "/w", "securityWarning": "Pushes to main" });
    assert_eq!(
        permission_request("CodexCommandApproval", &acp).as_deref(),
        Some("git push\n\nPushes to main")
    );
    let files = json!({ "codexMethod": "m", "acpOptions": [{ "_meta": 1 }], "grantRoot": "/etc" });
    let shown = permission_request("CodexFileChangeApproval", &files).unwrap();
    assert!(shown.contains("/etc") && !shown.contains("_meta") && !shown.contains("codexMethod"));
}

/// The feed itself, not only the helper: nothing is cut on the wire.
#[test]
fn a_permission_item_carries_the_whole_request() {
    let long = format!("echo {} && rm -rf ~/x", "a".repeat(400));
    assert_eq!(
        one_item("Bash", json!({ "command": long }))["target"],
        json!(long)
    );
    let item = one_item(
        "mcp__db__query",
        json!({ "path": "main.db", "sql": "DROP TABLE t" }),
    );
    assert!(item["target"].as_str().unwrap().contains("DROP TABLE t"));
}

#[test]
fn targets_prefer_the_command_and_truncate() {
    assert_eq!(
        tool_target(&json!({"command": "cargo test", "description": "x"})).as_deref(),
        Some("cargo test")
    );
    assert_eq!(
        tool_target(&json!({"command": ["git", "push"]})).as_deref(),
        Some("git push")
    );
    let long = "a".repeat(500);
    assert_eq!(
        tool_target(&json!({ "file_path": long })).unwrap().len(),
        TARGET_MAX_CHARS
    );
    assert_eq!(tool_target(&json!({"other": 1})), None);
}

#[test]
fn summary_counts_per_workspace_and_skips_idle_sessions() {
    let live = vec![
        session(
            "c1",
            "w1",
            true,
            vec![pending("t1", "AskUserQuestion", json!({}))],
        ),
        session(
            "c2",
            "w1",
            false,
            vec![
                pending("t2", "ExitPlanMode", json!({})),
                pending("t3", "AskUserQuestion", json!({})),
            ],
        ),
        session("c3", "w2", true, vec![]),
        session("c4", "w3", false, vec![]),
    ];
    let s = summary(&live, 7);
    assert_eq!((s.running, s.needs_you, s.server_time), (2, 3, 7));
    assert_eq!(
        s.workspaces,
        vec![
            WorkspaceCounts {
                workspace_id: "w1".into(),
                running: 1,
                needs_you: 3
            },
            WorkspaceCounts {
                workspace_id: "w2".into(),
                running: 1,
                needs_you: 0
            },
        ]
    );
}

#[test]
fn waits_are_stamped_once_and_forgotten_when_answered() {
    let t = InboxTracker::new();
    let live = vec![session(
        "c",
        "w",
        false,
        vec![pending("t", "X", Value::Null)],
    )];
    t.observe(&live, 100);
    t.observe(&live, 200);
    assert_eq!(t.waiting_since("c", "t"), Some(100));
    t.observe(&[], 300);
    assert_eq!(t.waiting_since("c", "t"), None);
    t.observe(&live, 400);
    assert_eq!(t.waiting_since("c", "t"), Some(400));
}

fn stream(chat: &str, inner: Value) -> Value {
    json!({"chat_session_id": chat, "event": {"Stream": {"type": "stream_event", "event": inner}}})
}

#[test]
fn the_latest_tool_and_its_target_come_from_the_stream() {
    let t = InboxTracker::new();
    t.observe(&[session("c", "w", true, vec![])], 1);
    t.observe_stream_payload(&stream(
        "c",
        json!({"type": "content_block_start", "index": 1,
               "content_block": {"type": "tool_use", "id": "tu", "name": "Bash"}}),
    ));
    assert_eq!(
        t.latest_tool("c"),
        Some(LatestTool {
            name: "Bash".into(),
            target: None
        })
    );
    for part in [r#"{"comm"#, r#"and": "cargo t"#, r#"est -p x", "desc"#] {
        t.observe_stream_payload(&stream(
            "c",
            json!({"type": "content_block_delta", "index": 1,
                   "delta": {"type": "input_json_delta", "partial_json": part}}),
        ));
    }
    assert_eq!(
        t.latest_tool("c").unwrap().target.as_deref(),
        Some("cargo test -p x")
    );
    // A run that ends forgets its tool.
    t.observe(&[session("c", "w", false, vec![])], 2);
    assert_eq!(t.latest_tool("c"), None);
}

#[test]
fn a_partial_string_is_not_read_until_it_closes() {
    assert_eq!(string_field_for_test(r#"{"file_path": "/a/b"#), None);
    assert_eq!(
        string_field_for_test(r#"{"file_path": "/a/\"q\".rs", "content": "#).as_deref(),
        Some("/a/\"q\".rs")
    );
}

fn string_field_for_test(s: &str) -> Option<String> {
    tracker_string_field(s, "file_path")
}

use super::tracker::string_field as tracker_string_field;

fn ask(chat: &str, ws: &str, id: &str) -> LiveSession {
    session(
        chat,
        ws,
        false,
        vec![pending(id, "AskUserQuestion", Value::Null)],
    )
}

/// A burst of changes, sampled on consecutive ticks, is announced once
/// after it settles; a change that reverts before settling is not
/// announced at all.
#[test]
fn a_burst_is_announced_once() {
    let mut d = ChangeDetector::new();
    assert!(d.sample(&[]).is_empty());
    let mut announced = 0;
    // Three prompts appear over three ticks, then nothing changes.
    let steps = [
        vec![ask("c", "w", "1")],
        vec![ask("c", "w", "1"), ask("c2", "w", "2")],
        vec![ask("c", "w", "1"), ask("c2", "w", "2"), ask("c3", "w", "3")],
    ];
    for live in &steps {
        announced += d.sample(live).len();
    }
    for _ in 0..5 {
        announced += d.sample(&steps[2]).len();
    }
    assert_eq!(announced, 1);
    // Answered and asked again within one tick: no net change.
    let mut flicker = steps[2].clone();
    flicker.pop();
    assert!(d.sample(&flicker).is_empty());
    assert!(d.sample(&steps[2]).is_empty());
    assert!(d.sample(&steps[2]).is_empty());
}

/// A workspace that keeps changing is still announced, at most every few
/// ticks.
#[test]
fn a_workspace_that_never_settles_is_still_announced() {
    let mut d = ChangeDetector::new();
    let mut announced = 0;
    for i in 0..10 {
        announced += d.sample(&[ask("c", "w", &i.to_string())]).len();
    }
    assert!((1..=3).contains(&announced), "announced {announced}");
}

/// Workspaces are announced separately, and a workspace whose last item
/// is answered is announced (so its count drops to zero).
#[test]
fn each_workspace_is_announced_on_its_own() {
    let mut d = ChangeDetector::new();
    let both = [ask("a", "w1", "1"), ask("b", "w2", "2")];
    d.sample(&both);
    assert_eq!(d.sample(&both), vec!["w1".to_string(), "w2".to_string()]);
    let only_w2 = [ask("b", "w2", "2")];
    d.sample(&only_w2);
    assert_eq!(d.sample(&only_w2), vec!["w1".to_string()]);
    // A running agent's tool use changes nothing.
    let mut running = session("b", "w2", true, vec![]);
    d.sample(std::slice::from_ref(&running));
    assert_eq!(
        d.sample(std::slice::from_ref(&running)),
        vec!["w2".to_string()]
    );
    running.pending.clear();
    assert!(d.sample(std::slice::from_ref(&running)).is_empty());
}

fn feed_json() -> Value {
    json!({
        "needs_you": [
            {"id": "a:1", "workspace_id": "in", "plan_file_path": "/h/.claude/plans/p.md",
             "kind": "plan", "secret_field": 1},
            {"id": "b:2", "workspace_id": "out"},
            {"id": "c:3"}
        ],
        "running": [
            {"chat_session_id": "a", "workspace_id": "in"},
            {"chat_session_id": "b", "workspace_id": "out"}
        ],
        "summary": {"running": 2, "needs_you": 3, "server_time": 5, "workspaces": [
            {"workspace_id": "in", "running": 1, "needs_you": 1},
            {"workspace_id": "out", "running": 1, "needs_you": 2}
        ]}
    })
}

/// A scoped caller sees only its workspaces' items, counts recomputed
/// from them, no host path, and no fields the filter does not know.
#[test]
fn a_scoped_feed_keeps_only_granted_workspaces() {
    let out = filter_for_scope(feed_json(), |ws| ws == "in");
    assert_eq!(
        out,
        json!({
            "needs_you": [{"id": "a:1", "workspace_id": "in", "kind": "plan"}],
            "running": [{"chat_session_id": "a", "workspace_id": "in"}],
            "summary": {"running": 1, "needs_you": 1, "server_time": 5, "workspaces": [
                {"workspace_id": "in", "running": 1, "needs_you": 1}
            ]}
        })
    );
}

#[test]
fn a_scope_with_nothing_gets_an_empty_feed() {
    let out = filter_for_scope(feed_json(), |_| false);
    assert_eq!(out["needs_you"], json!([]));
    assert_eq!(out["summary"]["needs_you"], 0);
    assert_eq!(out["summary"]["workspaces"], json!([]));
    let garbage = filter_for_scope(json!("nope"), |_| true);
    assert_eq!(garbage["running"], json!([]));
}

#[test]
fn no_longer_pending_errors_are_recognised() {
    assert!(is_no_longer_pending(
        "No pending permission request for tool_use_id t (pending: [])"
    ));
    assert!(is_no_longer_pending(
        "No pending MCP interaction for tool_use_id t"
    ));
    assert!(is_no_longer_pending("Session not found"));
    assert!(is_no_longer_pending("Agent session is not active"));
    assert!(!is_no_longer_pending(
        "Pending tool for t is ExitPlanMode, not AskUserQuestion"
    ));
}

#[test]
fn the_feed_names_orders_and_classifies_items() {
    use crate::db::test_support::{make_repo, make_workspace};
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r", "/r", "Repo")).unwrap();
    db.insert_workspace(&make_workspace("w", "r", "Work"))
        .unwrap();
    let chat = db.create_chat_session("w").unwrap();

    let live = vec![
        session(
            &chat.id,
            "w",
            true,
            vec![
                pending("old", "AskUserQuestion", json!({"questions": []})),
                pending("plan", "ExitPlanMode", json!({"plan": "1. a\n2. b"})),
            ],
        ),
        // A session the database does not know: kept, with empty names.
        session(
            "ghost",
            "gone",
            false,
            vec![pending("p", "Bash", json!({"command": "ls"}))],
        ),
    ];
    // `old` (and the run) were seen at 10; `plan` and `p` at 20.
    let mut old_only = live[..1].to_vec();
    old_only[0].pending.truncate(1);
    let tracker = InboxTracker::new();
    tracker.observe(&old_only, 10);
    tracker.observe(&live, 20);

    let feed = build_feed(&db, &live, &tracker, 30).unwrap();
    let ids: Vec<&str> = feed.needs_you.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        // Ties (both seen at 20) are ordered by id; chat ids are UUIDs.
        vec![
            format!("{}:plan", chat.id),
            "ghost:p".to_string(),
            format!("{}:old", chat.id)
        ]
    );
    let plan = &feed.needs_you[0];
    assert_eq!(plan.kind, ItemKind::Plan);
    assert_eq!(plan.step_count, Some(2));
    assert_eq!(plan.workspace_name, "Work");
    assert_eq!(plan.repository_name, "Repo");
    assert_eq!(plan.chat_session_name, chat.name);
    assert_eq!(plan.answer_method, "submit_plan_approval");
    let ghost = &feed.needs_you[1];
    assert_eq!(ghost.kind, ItemKind::Permission);
    assert_eq!(ghost.target.as_deref(), Some("ls"));
    assert_eq!(ghost.workspace_name, "");
    assert_eq!(feed.needs_you[2].waiting_since, 10);
    assert_eq!(feed.running.len(), 1);
    assert_eq!(feed.running[0].started_at, 10);
    assert_eq!((feed.summary.running, feed.summary.needs_you), (1, 3));
}

/// `get_inbox` stamps without forgetting: a snapshot taken before the
/// watcher's latest sample cannot erase a wait the watcher recorded.
#[test]
fn a_stale_snapshot_never_erases_stamps() {
    let t = InboxTracker::new();
    t.observe(&[ask("c", "w", "t")], 100);
    t.stamp(&[], 200);
    assert_eq!(t.waiting_since("c", "t"), Some(100));
    t.stamp(&[ask("c", "w", "u")], 300);
    assert_eq!(t.waiting_since("c", "u"), Some(300));
}

/// A session without a workspace id is never announced (an event with an
/// empty id would reach no scoped caller and tell the rest nothing).
#[test]
fn an_empty_workspace_id_is_never_announced() {
    let mut d = ChangeDetector::new();
    let live = [ask("c", "", "1")];
    for _ in 0..6 {
        assert!(d.sample(&live).is_empty());
    }
}

/// A stream relayed from another machine is not this host's agent.
#[test]
fn a_relayed_stream_is_ignored() {
    let t = InboxTracker::new();
    t.observe(&[session("c", "w", true, vec![])], 1);
    let mut payload = stream(
        "c",
        json!({"type": "content_block_start", "index": 0,
               "content_block": {"type": "tool_use", "id": "tu", "name": "Bash"}}),
    );
    payload["remote_connection_id"] = json!("peer");
    t.observe_stream_payload(&payload);
    assert_eq!(t.latest_tool("c"), None);
}

/// The input an ACP agent's permission request leaves in the desktop's
/// pending map (`agent::acp::protocol`, `session/request_permission`), with
/// keys the feed must not pass on: cwd, env-like option metadata, the
/// agent label and the old/new text of an edit.
fn acp_permission_input() -> Value {
    json!({
        "acpMethod": "session/request_permission",
        "acpOptions": [
            {"optionId": "always-1", "name": "Always allow git", "kind": "allow_always",
             "_meta": {"env": {"TOKEN": "s3cret"}, "path": "/Users/me/.ssh"}},
            {"optionId": "once-1", "name": "Allow", "kind": "allow_once"},
            {"optionId": "reject-1", "name": "Reject", "kind": "reject_once"},
            {"optionId": "odd-1", "kind": "something_new"},
            {"optionId": "", "name": "Blank id", "kind": "allow_once"},
            {"optionId": "no-kind", "name": "No kind"},
            "nonsense"
        ],
        "codexApprovalKind": "commandExecution",
        "codexAgentLabel": "Gemini",
        "command": "git push",
        "cwd": "/Users/me/secret-project",
        "oldText": "before",
        "newText": "after",
        "reason": "Push the branch"
    })
}

fn one_item(tool_name: &str, input: Value) -> Value {
    let db = Database::open_in_memory().unwrap();
    let live = vec![session(
        "chat-acp",
        "ws-acp",
        false,
        vec![pending("call-1", tool_name, input)],
    )];
    let tracker = InboxTracker::new();
    tracker.observe(&live, 7);
    let feed = build_feed(&db, &live, &tracker, 9).unwrap();
    serde_json::to_value(&feed.needs_you[0]).unwrap()
}

/// The wire shape of an ACP permission item, pinned: each option's id and
/// kind as the agent sent them (in its order, unknown kinds kept), and
/// nothing else from the options (not even the name) or the input. The phone decodes this
/// same literal in `src/ui-mobile/src/client/inbox.test.ts`.
#[test]
fn an_acp_permission_item_carries_only_id_and_kind_of_each_option() {
    assert_eq!(
        one_item("CodexCommandApproval", acp_permission_input()),
        json!({
            "id": "chat-acp:call-1",
            "kind": "permission",
            "workspace_id": "ws-acp",
            "workspace_name": "",
            "repository_id": "",
            "repository_name": "",
            "chat_session_id": "chat-acp",
            "chat_session_name": "",
            "tool_use_id": "call-1",
            "tool_name": "CodexCommandApproval",
            "answer_method": "submit_agent_approval",
            "waiting_since": 7,
            "target": "git push",
            "permission_options": [
                {"option_id": "always-1", "kind": "allow_always"},
                {"option_id": "once-1", "kind": "allow_once"},
                {"option_id": "reject-1", "kind": "reject_once"},
                {"option_id": "odd-1", "kind": "something_new"}
            ]
        })
    );
}

/// D103: with nothing that allows the request once, the phone has to offer
/// the agent's own options, so their names come along, and an option without a
/// kind does too. The phone decodes this same literal.
#[test]
fn options_the_user_must_choose_from_carry_their_names() {
    let mut input = acp_permission_input();
    input["acpOptions"] = json!([
        {"optionId": "always-1", "name": "Always allow git push", "kind": "Allow_Always"},
        {"optionId": "bare-1", "name": "Go on"},
        {"optionId": "reject-1", "name": "Reject", "kind": "reject_once"}
    ]);
    assert_eq!(
        one_item("CodexCommandApproval", input)["permission_options"],
        json!([
            {"option_id": "always-1", "kind": "Allow_Always", "name": "Always allow git push"},
            {"option_id": "bare-1", "kind": "", "name": "Go on"},
            {"option_id": "reject-1", "kind": "reject_once"}
        ])
    );
}

/// An ACP agent that offers nothing to choose can only be denied, and the phone
/// is told so with an empty list.
#[test]
fn an_acp_item_without_options_says_so() {
    let mut input = acp_permission_input();
    for options in [json!([]), json!([{"optionId": " "}]), Value::Null] {
        input["acpOptions"] = options;
        let item = one_item("CodexCommandApproval", input.clone());
        assert_eq!(item["permission_options"], json!([]));
    }
}

/// Every other agent's permission item is unchanged on the wire: no
/// `permission_options` key at all. So are questions and plans that carry
/// `acpOptions` (formless `interaction_*` questions do): only permission
/// items list options.
#[test]
fn items_without_acp_options_are_unchanged_on_the_wire() {
    let bash = one_item("Bash", json!({"command": "ls", "description": "list"}));
    assert_eq!(
        bash,
        json!({
            "id": "chat-acp:call-1",
            "kind": "permission",
            "workspace_id": "ws-acp",
            "workspace_name": "",
            "repository_id": "",
            "repository_name": "",
            "chat_session_id": "chat-acp",
            "chat_session_name": "",
            "tool_use_id": "call-1",
            "tool_name": "Bash",
            "answer_method": "submit_agent_approval",
            "waiting_since": 7,
            "target": "ls"
        })
    );
    let mut question = acp_permission_input();
    question["questions"] = json!([{"question": "Go?", "options": []}]);
    let item = one_item("AskUserQuestion", question);
    assert!(item.get("permission_options").is_none(), "{item}");
    assert!(item.get("target").is_none(), "{item}");
}

/// An optional ACP elicitation field (`agent::acp::elicitation` sets
/// `optional: true`) is optional in the feed; a question that never says
/// so has no `optional` key, exactly as before.
#[test]
fn an_optional_question_is_marked_and_others_are_unchanged() {
    let item = one_item(
        "AskUserQuestion",
        json!({"questions": [
            {"id": "notes", "header": "Notes", "question": "Anything else?",
             "multiSelect": false, "options": [], "optional": true},
            {"question": "Which?", "multiSelect": true,
             "options": [{"label": "A", "description": "first"}]},
            {"question": "Odd flag?", "options": [], "optional": "yes"}
        ]}),
    );
    assert_eq!(
        item["questions"],
        json!([
            {"question": "Anything else?", "header": "Notes", "multi_select": false,
             "options": [], "optional": true},
            {"question": "Which?", "header": null, "multi_select": true,
             "options": [{"label": "A", "description": "first"}]},
            {"question": "Odd flag?", "header": null, "multi_select": false, "options": []}
        ])
    );
}

/// A scoped caller keeps the options of items in its workspaces (they are
/// part of what it may answer) and never sees an out-of-scope item's.
#[test]
fn a_scoped_feed_keeps_options_only_on_items_it_may_see() {
    let options = json!([{"option_id": "once-1", "kind": "allow_once"}]);
    let feed = json!({
        "needs_you": [
            {"id": "a:1", "workspace_id": "in", "kind": "permission", "permission_options": options},
            {"id": "b:2", "workspace_id": "out", "kind": "permission",
             "permission_options": [{"option_id": "other", "kind": "allow_once"}]}
        ],
        "running": [],
        "summary": {"running": 0, "needs_you": 2, "server_time": 5, "workspaces": [
            {"workspace_id": "in", "running": 0, "needs_you": 1},
            {"workspace_id": "out", "running": 0, "needs_you": 1}
        ]}
    });
    let out = filter_for_scope(feed, |ws| ws == "in");
    assert_eq!(
        out["needs_you"],
        json!([{"id": "a:1", "workspace_id": "in", "kind": "permission", "permission_options": options}])
    );
    assert!(!out.to_string().contains("other"), "{out}");
}

/// A phone reads an item from an older host (no `optional`, no
/// `permission_options`) with both at their defaults.
#[test]
fn an_item_from_an_older_host_reads_with_defaults() {
    let item: NeedsYouItem = serde_json::from_value(json!({
        "id": "c:t", "kind": "question", "workspace_id": "w", "chat_session_id": "c",
        "tool_use_id": "t", "questions": [{"question": "Q?", "options": []}]
    }))
    .unwrap();
    assert!(item.permission_options.is_none());
    assert!(!item.questions.unwrap()[0].optional);
}

/// The options of a permission asked as a question carry the id to answer with
/// and the kind; another agent's question never does, whatever its input says.
#[test]
fn a_permission_asked_as_a_question_names_its_options() {
    let option =
        json!({"label": "Go", "description": "a", "optionId": "a", "kind": "allow_always"});
    let mut input = json!({"questions": [{"question": "Go on?", "options": [option]}]});
    let shown = |input: &Value| {
        one_item("AskUserQuestion", input.clone())["questions"][0]["options"][0].clone()
    };
    assert_eq!(shown(&input), json!({"label": "Go", "description": "a"}));
    input["acpMethod"] = json!("session/request_permission");
    assert_eq!(
        shown(&input),
        json!({"label": "Go", "description": "a", "option_id": "a", "kind": "allow_always"})
    );
}
