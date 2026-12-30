//! The Inbox feed (`get_inbox`) and its change event (`inbox-changed`) on
//! the headless server (#1184).
//!
//! Scoped callers (relay person grants) are checked through the same
//! functions the relay acceptor applies to every call and event
//! (`authorize_session_call`, `scoped_result`, `may_receive`,
//! `event_in_scope`), so these tests break if any of those protections or
//! the feed's rows in their tables are removed.
//!
//! Waiting prompts belong to a real `PersistentSession` whose `claude` is a
//! stand-in script (Unix only), so answers travel the real path to stdin.
#![cfg(unix)]

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use claudette::agent::{AgentSettings, PersistentSession, resolve_claude_path_blocking};
use claudette::db::Database;
use claudette::model::capabilities::{self, HostKind, inbox::INBOX};
use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};
use claudette::ops::inbox::{INBOX_CHANGED_EVENT, is_no_longer_pending};
use claudette::plugin_runtime::PluginRegistry;
use claudette::remote_access::scope::{CachedLookup, Scope, event_in_scope};
use claudette::remote_access::{CallerContext, Role, events::may_receive};
use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;
use claudette_server::handler::{
    ApprovalKind, dispatch, handle_submit_agent_answer, handle_submit_approval,
};
use claudette_server::host::{StandaloneHost, authorize_session_call, scoped_result};
use claudette_server::ws::{AgentSessionState, PendingPermission, ServerState};
use claudette_server::{RpcHost, ServerOptions};
use serde_json::{Value, json};

struct Fixture {
    dir: tempfile::TempDir,
    state: Arc<ServerState>,
    /// Chat ids in workspace `w-in` (repository `r-in`) and `w-out`
    /// (repository `r-out`).
    chat_in: String,
    chat_out: String,
}

fn repo(id: &str) -> Repository {
    Repository {
        id: id.into(),
        path: format!("/repos/{id}"),
        name: format!("{id}-name"),
        path_slug: id.into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}

fn workspace(id: &str, repo: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: repo.into(),
        name: format!("{id}-name"),
        branch_name: format!("claudette/{id}"),
        worktree_path: None,
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    }
}

fn setup() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("test.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repo("r-in")).unwrap();
    db.insert_repository(&repo("r-out")).unwrap();
    db.insert_workspace(&workspace("w-in", "r-in")).unwrap();
    db.insert_workspace(&workspace("w-out", "r-out")).unwrap();
    let chat_in = db.create_chat_session("w-in").unwrap().id;
    let chat_out = db.create_chat_session("w-out").unwrap().id;
    let worktrees = dir.path().join("workspaces");
    std::fs::create_dir_all(&worktrees).unwrap();
    let state = Arc::new(ServerState::new_with_plugins(
        db_path,
        worktrees,
        PluginRegistry::discover(dir.path()),
    ));
    Fixture {
        dir,
        state,
        chat_in,
        chat_out,
    }
}

fn agent(workspace_id: &str, running: bool) -> AgentSessionState {
    AgentSessionState {
        workspace_id: workspace_id.into(),
        session_id: uuid::Uuid::new_v4().to_string(),
        turn_count: 1,
        active_pid: running.then_some(4242),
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

/// The stand-in `claude`: appends whatever it is sent on stdin to
/// `stdin.log` in its working directory, and exits when stdin closes.
///
/// It is found the way the real CLI is, through `PATH`, so the directory is
/// put first on this test process's `PATH` once, before the first lookup
/// caches the path. Nothing else in this binary resolves `claude`, and the
/// path is checked before anything is spawned, so the real CLI never runs.
fn stand_in_claude() -> &'static Path {
    static BIN: OnceLock<(tempfile::TempDir, PathBuf)> = OnceLock::new();
    &BIN.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("claude");
        std::fs::write(&bin, "#!/bin/sh\nexec cat >> \"$PWD/stdin.log\"\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(
            std::iter::once(dir.path().to_path_buf()).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        // SAFETY: done once, inside `get_or_init`, before this binary reads
        // `PATH` for the agent; the other tests here never mutate the env.
        unsafe { std::env::set_var("PATH", joined) };
        let bin = bin.canonicalize().unwrap();
        (dir, bin)
    })
    .1
}

/// A session with a live CLI, as the server holds one while a turn waits
/// on a prompt. Its stand-in records what it is sent in `cwd/stdin.log`.
async fn live_agent(workspace_id: &str, cwd: &Path) -> AgentSessionState {
    let bin = stand_in_claude();
    let resolved = PathBuf::from(resolve_claude_path_blocking());
    assert_eq!(
        resolved.canonicalize().ok().as_deref(),
        Some(bin),
        "`claude` must resolve to the stand-in"
    );
    let mut agent = agent(workspace_id, true);
    let ps = PersistentSession::start(
        cwd,
        &agent.session_id,
        false,
        &[],
        None,
        &AgentSettings::default(),
        None,
        None,
        None,
    )
    .await
    .unwrap();
    agent.active_pid = Some(ps.pid());
    agent.persistent_session = Some(Arc::new(ps));
    agent
}

/// What the agent of `f` has been sent on stdin so far.
fn sent(f: &Fixture) -> String {
    std::fs::read_to_string(f.dir.path().join("stdin.log")).unwrap_or_default()
}

/// Seed a waiting prompt, as the server's turn bridge records one: the
/// turn is blocked on it and the agent's CLI is there to take the answer.
async fn ask(
    f: &Fixture,
    chat: &str,
    workspace: &str,
    tool_use_id: &str,
    tool: &str,
    input: Value,
) {
    if !f.state.agents.read().await.contains_key(chat) {
        let live = live_agent(workspace, f.dir.path()).await;
        f.state.agents.write().await.insert(chat.to_string(), live);
    }
    let mut agents = f.state.agents.write().await;
    agents.get_mut(chat).unwrap().pending_permissions.insert(
        tool_use_id.to_string(),
        PendingPermission {
            request_id: format!("req-{tool_use_id}"),
            tool_name: tool.to_string(),
            original_input: input,
            child_owned: false,
        },
    );
}

async fn answered(f: &Fixture, chat: &str, tool_use_id: &str) {
    let mut agents = f.state.agents.write().await;
    agents
        .get_mut(chat)
        .unwrap()
        .pending_permissions
        .remove(tool_use_id);
}

async fn feed(f: &Fixture) -> Value {
    dispatch(&f.state, "get_inbox", json!({})).await.unwrap()
}

fn ids(feed: &Value) -> Vec<String> {
    feed["needs_you"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["tool_use_id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn each_item_kind_appears_and_disappears() {
    let f = setup();
    let (c, w) = (f.chat_in.clone(), "w-in");
    ask(&f, &c, w, "q", "AskUserQuestion", json!({"questions": [
        {"question": "Which?", "header": "H", "options": [{"label": "A", "description": "first"}]}
    ]}))
    .await;
    ask(
        &f,
        &c,
        w,
        "p",
        "ExitPlanMode",
        json!({"plan": "1. a\n2. b\n3. c"}),
    )
    .await;
    ask(
        &f,
        &c,
        w,
        "x",
        "CodexCommandApproval",
        json!({"command": "make deploy"}),
    )
    .await;

    let got = feed(&f).await;
    let item = |id: &str| -> Value {
        got["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["tool_use_id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("{id} missing from {got}"))
    };
    let q = item("q");
    assert_eq!(q["kind"], "question");
    assert_eq!(q["answer_method"], "submit_agent_answer");
    assert_eq!(q["id"], format!("{c}:q"));
    assert_eq!(q["workspace_id"], w);
    assert_eq!(q["workspace_name"], "w-in-name");
    assert_eq!(q["repository_id"], "r-in");
    assert_eq!(q["repository_name"], "r-in-name");
    assert_eq!(q["chat_session_id"], c.as_str());
    assert_eq!(q["questions"][0]["options"][0]["description"], "first");
    assert!(q["waiting_since"].as_i64().unwrap() > 0);
    let p = item("p");
    assert_eq!(p["kind"], "plan");
    assert_eq!(p["answer_method"], "submit_plan_approval");
    assert_eq!(p["step_count"], 3);
    let x = item("x");
    assert_eq!(x["kind"], "permission");
    assert_eq!(x["answer_method"], "submit_agent_approval");
    assert_eq!(x["target"], "make deploy");

    for id in ["q", "p", "x"] {
        answered(&f, &c, id).await;
        let after = feed(&f).await;
        assert!(!ids(&after).contains(&id.to_string()), "{id} still listed");
    }
    assert_eq!(feed(&f).await["summary"]["needs_you"], 0);
}

/// Newest first, and a refetch returns the same ids, times and order (a
/// phone reconnecting neither loses nor duplicates an item).
#[tokio::test]
async fn items_are_newest_first_and_stable_across_refetches() {
    let f = setup();
    ask(
        &f,
        &f.chat_in,
        "w-in",
        "first",
        "AskUserQuestion",
        json!({}),
    )
    .await;
    feed(&f).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    ask(
        &f,
        &f.chat_out,
        "w-out",
        "second",
        "ExitPlanMode",
        json!({}),
    )
    .await;
    let one = feed(&f).await;
    assert_eq!(ids(&one), ["second", "first"]);
    tokio::time::sleep(Duration::from_millis(20)).await;
    let two = feed(&f).await;
    assert_eq!(one["needs_you"], two["needs_you"]);
}

/// Two prompts waiting in one session are two items.
#[tokio::test]
async fn a_session_with_two_pending_prompts_lists_both() {
    let f = setup();
    ask(&f, &f.chat_in, "w-in", "a", "AskUserQuestion", json!({})).await;
    ask(&f, &f.chat_in, "w-in", "b", "AskUserQuestion", json!({})).await;
    let mut got = ids(&feed(&f).await);
    got.sort();
    assert_eq!(got, ["a", "b"]);
}

#[tokio::test]
async fn the_summary_counts_running_and_waiting() {
    let f = setup();
    f.state
        .agents
        .write()
        .await
        .insert(f.chat_out.clone(), agent("w-out", true));
    ask(&f, &f.chat_in, "w-in", "a", "AskUserQuestion", json!({})).await;
    ask(&f, &f.chat_in, "w-in", "b", "ExitPlanMode", json!({})).await;
    // An idle session with nothing waiting is not counted.
    f.state
        .agents
        .write()
        .await
        .insert("idle".into(), agent("w-in", false));

    let got = feed(&f).await;
    // Both chats run: `w-out` working, `w-in` blocked on its prompts.
    assert_eq!(got["summary"]["running"], 2);
    assert_eq!(got["summary"]["needs_you"], 2);
    assert!(got["summary"]["server_time"].as_i64().unwrap() > 0);
    let out = got["running"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["chat_session_id"] == f.chat_out.as_str())
        .unwrap();
    assert_eq!(out["workspace_name"], "w-out-name");
    assert_eq!(
        got["summary"]["workspaces"],
        json!([
            {"workspace_id": "w-in", "running": 1, "needs_you": 2},
            {"workspace_id": "w-out", "running": 1, "needs_you": 0},
        ])
    );

    // The Pair screen's cheap call: the same counts, no lists.
    let cheap = dispatch(&f.state, "get_inbox", json!({"summary_only": true}))
        .await
        .unwrap();
    assert_eq!(cheap["needs_you"], json!([]));
    assert_eq!(cheap["running"], json!([]));
    assert_eq!(cheap["summary"]["needs_you"], 2);
    assert_eq!(cheap["summary"]["workspaces"], got["summary"]["workspaces"]);
}

/// Answering an item whose agent session has ended (the item is gone from
/// the feed) is the distinguishable "no longer pending" error, for every
/// answer RPC the feed names.
#[tokio::test]
async fn answering_a_prompt_that_is_gone_is_no_longer_pending() {
    let f = setup();
    ask(&f, &f.chat_in, "w-in", "q", "AskUserQuestion", json!({})).await;
    // The agent exits: the server drops the session, prompts and all.
    f.state.agents.write().await.remove(&f.chat_in);
    assert!(ids(&feed(&f).await).is_empty());

    let errors = [
        handle_submit_agent_answer(
            &f.state,
            &f.chat_in,
            "q",
            HashMap::new(),
            None,
            None,
            Role::Collaborator,
        )
        .await,
        handle_submit_approval(
            &f.state,
            &f.chat_in,
            "q",
            true,
            None,
            ApprovalKind::PlanModeOnly,
        )
        .await,
        handle_submit_approval(
            &f.state,
            &f.chat_in,
            "q",
            true,
            None,
            ApprovalKind::AnyApprovalTool,
        )
        .await,
    ];
    for e in errors {
        let e = e.unwrap_err();
        assert!(is_no_longer_pending(&e), "not recognised: {e}");
    }
}

fn scoped(role: Role, scope: Scope) -> CallerContext {
    CallerContext::relay_session("s", "Kim", role, Arc::new(scope), "dev", "acct")
}

fn granted_workspace(ws: &str) -> Scope {
    Scope::Granted {
        workspaces: BTreeSet::from([ws.to_string()]),
        repositories: BTreeSet::new(),
    }
}

/// The feed as a remote caller receives it: role and scope checked, the
/// result narrowed, exactly as the relay acceptor serves a call.
async fn feed_as(f: &Fixture, caller: &CallerContext) -> Result<Value, String> {
    let host = StandaloneHost {
        state: Arc::clone(&f.state),
    };
    let call = authorize_session_call(&host, caller, "get_inbox", json!({}), &|_| false)
        .await
        .map_err(|e| e.to_string())?;
    let result = host.dispatch(call).await?;
    Ok(scoped_result(&host, caller, "get_inbox", result))
}

async fn seed_both_workspaces(f: &Fixture) {
    ask(f, &f.chat_in, "w-in", "mine", "AskUserQuestion", json!({})).await;
    ask(
        f,
        &f.chat_out,
        "w-out",
        "theirs",
        "ExitPlanMode",
        json!({"plan": "see /h/.claude/plans/p.md"}),
    )
    .await;
    f.state
        .agents
        .write()
        .await
        .get_mut(&f.chat_out)
        .unwrap()
        .active_pid = Some(1);
}

/// A caller granted one workspace sees only that workspace's items, runs
/// and counts.
#[tokio::test]
async fn a_scoped_caller_sees_only_its_workspaces() {
    let f = setup();
    seed_both_workspaces(&f).await;
    let got = feed_as(&f, &scoped(Role::Viewer, granted_workspace("w-in")))
        .await
        .unwrap();
    assert_eq!(ids(&got), ["mine"]);
    assert_eq!(got["running"].as_array().unwrap().len(), 1);
    assert_eq!(got["running"][0]["chat_session_id"], f.chat_in.as_str());
    assert_eq!(got["summary"]["needs_you"], 1);
    assert_eq!(got["summary"]["running"], 1);
    assert!(!got.to_string().contains("w-out"), "{got}");

    // A repository grant covers its workspaces.
    let by_repo = Scope::Granted {
        workspaces: BTreeSet::new(),
        repositories: BTreeSet::from(["r-out".to_string()]),
    };
    let got = feed_as(&f, &scoped(Role::Viewer, by_repo)).await.unwrap();
    assert_eq!(ids(&got), ["theirs"]);
    // The plan file is a host path only whole-machine Owners may read.
    assert!(got["needs_you"][0].get("plan_file_path").is_none(), "{got}");
    assert_eq!(got["summary"]["running"], 1);

    // Granted nothing: an empty feed, not an error and not `null`.
    let got = feed_as(&f, &scoped(Role::Viewer, Scope::Nothing))
        .await
        .unwrap();
    assert_eq!(ids(&got), Vec::<String>::new());
    assert_eq!(got["summary"]["needs_you"], 0);

    // The whole machine sees both, host path included.
    let got = feed_as(&f, &scoped(Role::Viewer, Scope::Machine))
        .await
        .unwrap();
    assert_eq!(ids(&got).len(), 2);
    assert!(got.to_string().contains("/h/.claude/plans/p.md"));
}

/// Every role from Viewer up may read the feed; an unauthenticated client
/// may not.
#[tokio::test]
async fn the_feed_needs_authentication_and_viewer_suffices() {
    let f = setup();
    ask(&f, &f.chat_in, "w-in", "q", "AskUserQuestion", json!({})).await;
    let got = feed_as(&f, &scoped(Role::Viewer, Scope::Machine)).await;
    assert_eq!(ids(&got.unwrap()), ["q"]);

    let config_dir = tempfile::tempdir().unwrap();
    let handle = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: Some("t".into()),
            no_mdns: true,
            config_path: Some(config_dir.path().join("server.toml")),
            tls_dir: Some(config_dir.path().to_path_buf()),
        },
        Arc::new(StandaloneHost {
            state: Arc::clone(&f.state),
        }),
    )
    .await
    .unwrap();
    let t = WebSocketTransport::connect("127.0.0.1", handle.port, None)
        .await
        .unwrap()
        .transport;
    let resp = t
        .send(json!({"method": "get_inbox", "params": {}}))
        .await
        .unwrap();
    assert!(resp.get("result").is_none(), "{resp}");
    assert_eq!(resp["error"]["message"], "Must authenticate first");
}

fn changed(ws: &str) -> Value {
    json!({"event": INBOX_CHANGED_EVENT, "payload": {"workspace_id": ws}})
}

/// A scoped caller receives the change event only for its workspaces;
/// every role receives it (it carries nothing but an id).
#[tokio::test]
async fn a_scoped_caller_never_receives_change_events_for_other_workspaces() {
    let f = setup();
    let scope = granted_workspace("w-in");
    let mut lookup = CachedLookup::new(Some(f.state.db_path.clone()));
    let owns_pty = |_| false;
    assert!(event_in_scope(
        &scope,
        &mut lookup,
        &owns_pty,
        &changed("w-in")
    ));
    assert!(!event_in_scope(
        &scope,
        &mut lookup,
        &owns_pty,
        &changed("w-out")
    ));
    assert!(!event_in_scope(
        &scope,
        &mut lookup,
        &owns_pty,
        &changed("unknown")
    ));
    assert!(!event_in_scope(
        &scope,
        &mut lookup,
        &owns_pty,
        &json!({"event": INBOX_CHANGED_EVENT, "payload": {}})
    ));
    assert!(!event_in_scope(
        &Scope::Nothing,
        &mut lookup,
        &owns_pty,
        &changed("w-in")
    ));
    assert!(may_receive(Role::Viewer, &changed("w-in")));
}

/// Over a real socket: a burst of prompts is one `inbox-changed` event,
/// carrying only the workspace id, and the feed fetched after it shows the
/// whole burst.
#[tokio::test]
async fn a_burst_of_changes_is_one_event() {
    let f = setup();
    let config_dir = tempfile::tempdir().unwrap();
    let handle = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: Some("t".into()),
            no_mdns: true,
            config_path: Some(config_dir.path().join("server.toml")),
            tls_dir: Some(config_dir.path().to_path_buf()),
        },
        Arc::new(StandaloneHost {
            state: Arc::clone(&f.state),
        }),
    )
    .await
    .unwrap();
    let token = handle
        .connection_string()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    let t = WebSocketTransport::connect("127.0.0.1", handle.port, None)
        .await
        .unwrap()
        .transport;
    t.authenticate_pairing(&token, "phone").await.unwrap();
    let mut events = t.event_stream();
    // The first fetch starts the host's watcher.
    let first = t
        .send(json!({"method": "get_inbox", "params": {}}))
        .await
        .unwrap();
    assert_eq!(first["result"]["summary"]["needs_you"], 0, "{first}");
    tokio::time::sleep(Duration::from_millis(600)).await;

    for i in 0..5 {
        ask(
            &f,
            &f.chat_in,
            "w-in",
            &format!("q{i}"),
            "AskUserQuestion",
            json!({}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let mut received = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while let Ok(Ok(e)) = tokio::time::timeout_at(deadline, events.recv()).await {
        if e.event == INBOX_CHANGED_EVENT {
            received.push(e.payload);
        }
    }
    assert_eq!(received, [json!({"workspace_id": "w-in"})]);

    let after = t
        .send(json!({"method": "get_inbox", "params": {}}))
        .await
        .unwrap();
    assert_eq!(after["result"]["summary"]["needs_you"], 5);
}

/// Version skew. A new phone against a host that predates the feature sees
/// it absent (and the host answers the method with the legacy error); an
/// old phone, which gates on its own feature list and never asks for
/// `get_inbox`, is unaffected by the new string and event.
#[tokio::test]
async fn the_feature_is_absent_on_older_hosts_and_ignorable_by_older_phones() {
    // Both legacy answers mean the frozen baseline, which lacks `inbox`.
    let legacy_server =
        capabilities::features_from_reply(Err(capabilities::LEGACY_UNKNOWN_METHOD)).unwrap();
    let legacy_desktop = capabilities::features_from_reply(Ok(&json!({
        "protocol": "claudette-ipc", "version": 1, "app_version": "0.30.0", "methods": []
    })))
    .unwrap();
    for features in [legacy_server, legacy_desktop] {
        assert!(!features.iter().any(|f| f == INBOX));
    }
    assert!(!capabilities::BASELINE_FEATURES.contains(&INBOX));
    // This host advertises it.
    assert!(capabilities::host_features(HostKind::Server).contains(&INBOX));
    assert!(capabilities::host_features(HostKind::Desktop).contains(&INBOX));

    // The event's envelope is the one every client already reads, and its
    // name passes Tauri's event-name rule, so an old phone's listener
    // table simply has no entry for it.
    assert!(
        INBOX_CHANGED_EVENT
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-/:_".contains(c))
    );
}

/// A prompt whose agent process is gone (stopped, or its CLI died while
/// blocked) is still recorded, but can never be answered: the feed leaves
/// it out, and answering it is "no longer pending".
#[tokio::test]
async fn a_prompt_whose_agent_is_gone_is_left_out() {
    let f = setup();
    // The turn's pid is still recorded, but the CLI that would take the
    // answer is gone.
    let mut dead = agent("w-in", true);
    dead.pending_permissions.insert(
        "q".into(),
        PendingPermission {
            request_id: "req-q".into(),
            tool_name: "AskUserQuestion".into(),
            original_input: json!({}),
            child_owned: false,
        },
    );
    f.state.agents.write().await.insert(f.chat_in.clone(), dead);

    let got = feed(&f).await;
    assert!(ids(&got).is_empty(), "{got}");
    assert_eq!(got["summary"]["needs_you"], 0);
    // The recorded turn still counts as running; nothing is waiting.
    assert_eq!(
        got["summary"]["workspaces"],
        json!([{"workspace_id": "w-in", "needs_you": 0, "running": 1}])
    );

    let errors = [
        handle_submit_agent_answer(
            &f.state,
            &f.chat_in,
            "q",
            HashMap::new(),
            None,
            None,
            Role::Collaborator,
        )
        .await,
        handle_submit_approval(
            &f.state,
            &f.chat_in,
            "q",
            true,
            None,
            ApprovalKind::AnyApprovalTool,
        )
        .await,
    ];
    for e in errors {
        let e = e.unwrap_err();
        assert!(is_no_longer_pending(&e), "not recognised: {e}");
    }
}

/// The phone's main case, answering an item another client answered
/// first: the first answer reaches the agent once, and every later one
/// gets this server's "No pending permission request" text, which the
/// feed's classifier recognises. (The other two wordings are reached by
/// the tests above: "Session not found" and "Agent session is not active".)
#[tokio::test]
async fn a_prompt_answered_twice_is_no_longer_pending() {
    let f = setup();
    let c = f.chat_in.clone();
    ask(
        &f,
        &c,
        "w-in",
        "q",
        "AskUserQuestion",
        json!({"questions": []}),
    )
    .await;
    ask(&f, &c, "w-in", "p", "ExitPlanMode", json!({"plan": "1. a"})).await;
    assert_eq!(ids(&feed(&f).await).len(), 2);

    handle_submit_agent_answer(
        &f.state,
        &c,
        "q",
        HashMap::new(),
        None,
        None,
        Role::Collaborator,
    )
    .await
    .unwrap();
    handle_submit_approval(&f.state, &c, "p", true, None, ApprovalKind::PlanModeOnly)
        .await
        .unwrap();
    assert!(ids(&feed(&f).await).is_empty());

    let again = [
        handle_submit_agent_answer(
            &f.state,
            &c,
            "q",
            HashMap::new(),
            None,
            None,
            Role::Collaborator,
        )
        .await,
        handle_submit_agent_answer(
            &f.state,
            &c,
            "p",
            HashMap::new(),
            None,
            None,
            Role::Collaborator,
        )
        .await,
        handle_submit_approval(&f.state, &c, "p", true, None, ApprovalKind::PlanModeOnly).await,
        handle_submit_approval(&f.state, &c, "q", true, None, ApprovalKind::AnyApprovalTool).await,
    ];
    for e in again {
        let e = e.unwrap_err();
        assert!(
            e.starts_with("No pending permission request for tool_use_id "),
            "{e}"
        );
        assert!(is_no_longer_pending(&e), "not recognised: {e}");
    }

    // Each prompt's answer was written to the agent exactly once.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !(sent(&f).contains("req-q") && sent(&f).contains("req-p"))
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let log = sent(&f);
    assert_eq!(log.matches("req-q").count(), 1, "{log}");
    assert_eq!(log.matches("req-p").count(), 1, "{log}");
}

/// A permission asked as a question: the server refuses a Collaborator's
/// lasting choice, by name (as a client from before `option_id` sends it) or by
/// id, and keeps the prompt for an Approver (#1535).
#[tokio::test]
async fn a_lasting_answer_waits_for_an_approver() {
    let f = setup();
    let c = f.chat_in.clone();
    let host = StandaloneHost {
        state: f.state.clone(),
    };
    let input = json!({
        "acpMethod": "session/request_permission",
        "acpOptions": [
            {"optionId": "once", "name": "Allow", "kind": "allow_once"},
            {"optionId": "always", "name": "Always", "kind": "allow_always"},
        ],
        "questions": [{"question": "Go on?"}],
    });
    for id in ["q1", "q2"] {
        ask(&f, &c, "w-in", id, "AskUserQuestion", input.clone()).await;
    }
    let answer = async |role: Role, id: &str, name: &str, option: Option<&str>| {
        let mut params = json!({
            "chat_session_id": c, "tool_use_id": id, "answers": {"Go on?": name},
        });
        if let Some(option) = option {
            params["option_id"] = json!(option);
        }
        let caller = CallerContext::paired_session("s", "phone", role);
        let call =
            claudette_server::host::authorize_call(&host, &caller, "submit_agent_answer", params)
                .await
                .unwrap();
        host.dispatch(call).await
    };
    for (name, option) in [("Always", None), ("Allow", Some("always"))] {
        let err = answer(Role::Collaborator, "q1", name, option).await;
        let err = err.unwrap_err();
        assert!(err.contains("needs the Approver role"), "{err}");
    }
    assert_eq!(ids(&feed(&f).await).len(), 2);
    answer(Role::Collaborator, "q2", "Allow", None)
        .await
        .unwrap();
    answer(Role::Approver, "q1", "Always", None).await.unwrap();
    assert!(ids(&feed(&f).await).is_empty());
}
