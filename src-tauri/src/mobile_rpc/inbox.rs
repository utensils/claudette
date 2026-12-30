//! Inbox (A1) on the desktop host: arms for the methods this area declares
//! (`claudette::model::capabilities::inbox`) with the desktop among their
//! hosts. Only this area's work edits this file.
//!
//! The feed itself is built by [`claudette::ops::inbox`]; this file copies
//! the desktop's agent map (sessions started from the desktop window, the
//! CLI, and paired devices alike) into its host-neutral shape and runs the
//! change watcher. The watcher runs while the machine is shared: [`start`]
//! from `remote_host::TauriRpcHost::attach`, [`stop`] from its `detach`
//! (counted, since the local server and the relay host attach separately).
//! Its event, [`INBOX_CHANGED_EVENT`], reaches paired devices through the
//! host's `FORWARDED_EVENTS`.

#![cfg_attr(not(feature = "server"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use claudette::ops::inbox::{
    self, ChangeDetector, INBOX_CHANGED_EVENT, InboxTracker, LivePending, LiveSession,
};
use serde_json::Value;
use tauri::{AppHandle, Emitter, EventId, Listener, Manager};

use crate::commands::chat::interaction::is_synthetic_codex_plan_approval;
use crate::state::{AgentSessionState, AppState};

/// Serve `method` if this area owns it on this host; `None` otherwise.
pub(super) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    match method {
        "get_inbox" => Some(get_inbox(app, params).await),
        _ => None,
    }
}

async fn get_inbox(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let tracker = tracker(app);
    let state = app.state::<AppState>();
    let live = snapshot(&state, true).await;
    let db_path = state.db_path.clone();
    let params = params.clone();
    tokio::task::spawn_blocking(move || inbox::get_inbox(&db_path, &live, &tracker, &params))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

/// [`live_sessions`] over the app's state. The two maps are read one after
/// the other, never nested.
async fn snapshot(state: &AppState, with_input: bool) -> Vec<LiveSession> {
    let mcp: HashSet<String> = state
        .mcp_pending_replies
        .read()
        .await
        .keys()
        .cloned()
        .collect();
    live_sessions(&*state.agents.read().await, &mcp, with_input)
}

/// The desktop's agent map in the feed's host-neutral shape.
/// `with_input: false` leaves tool inputs out (change detection needs ids).
///
/// A prompt is listed only while it can still be answered: the session's
/// agent process is alive (`persistent_session`), or the answer does not
/// go to the process (a Claudette MCP prompt, in `mcp_pending`, or a
/// synthetic Codex plan approval). A CLI that died blocked on a question
/// leaves its entry behind, and answering it fails with `Agent session is
/// not active`; listing it would leave the phone a ghost it cannot clear.
pub(crate) fn live_sessions(
    agents: &HashMap<String, AgentSessionState>,
    mcp_pending: &HashSet<String>,
    with_input: bool,
) -> Vec<LiveSession> {
    agents
        .iter()
        .map(|(chat_session_id, agent)| LiveSession {
            chat_session_id: chat_session_id.clone(),
            workspace_id: agent.workspace_id.clone(),
            running: agent.active_pid.is_some(),
            pending: agent
                .pending_permissions
                .iter()
                .filter(|(tool_use_id, p)| {
                    agent.persistent_session.is_some()
                        || mcp_pending.contains(*tool_use_id)
                        || is_synthetic_codex_plan_approval(p)
                })
                .map(|(tool_use_id, p)| LivePending {
                    tool_use_id: tool_use_id.clone(),
                    tool_name: p.tool_name.clone(),
                    input: if with_input {
                        p.original_input.clone()
                    } else {
                        Value::Null
                    },
                })
                .collect(),
        })
        .collect()
}

/// The running watcher: how many hosts asked for it, its task and its
/// `agent-stream` listener.
struct Watch {
    hosts: usize,
    task: tauri::async_runtime::JoinHandle<()>,
    listener: EventId,
}

/// The app's inbox tracker and watcher, managed state once first used.
struct InboxRuntime {
    tracker: Arc<InboxTracker>,
    watch: Mutex<Option<Watch>>,
}

fn runtime(app: &AppHandle) -> tauri::State<'_, InboxRuntime> {
    if app.try_state::<InboxRuntime>().is_none() {
        // `manage` refuses a second value: a racing caller keeps the first.
        app.manage(InboxRuntime {
            tracker: Arc::new(InboxTracker::new()),
            watch: Mutex::new(None),
        });
    }
    app.state::<InboxRuntime>()
}

/// The tracker `get_inbox` shares with the watcher.
fn tracker(app: &AppHandle) -> Arc<InboxTracker> {
    Arc::clone(&runtime(app).tracker)
}

/// A host started sharing: run the watcher (once, however many hosts).
pub(crate) fn start(app: &AppHandle) {
    let runtime = runtime(app);
    let mut watch = runtime.watch.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(w) = watch.as_mut() {
        w.hosts += 1;
        return;
    }
    let for_stream = Arc::clone(&runtime.tracker);
    let listener = app.listen_any("agent-stream", move |event| {
        // Only tool-use blocks matter; skip parsing everything else.
        let raw = event.payload();
        if !raw.contains("content_block_") {
            return;
        }
        if let Ok(payload) = serde_json::from_str::<Value>(raw) {
            for_stream.observe_stream_payload(&payload);
        }
    });
    let app_for_task = app.clone();
    let tracker = Arc::clone(&runtime.tracker);
    let task = tauri::async_runtime::spawn(async move {
        let mut ticks = tokio::time::interval(inbox::POLL_INTERVAL);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut detector = ChangeDetector::new();
        loop {
            ticks.tick().await;
            let live = snapshot(&app_for_task.state::<AppState>(), false).await;
            tracker.observe(&live, inbox::now_ms());
            for workspace_id in detector.sample(&live) {
                let _ =
                    app_for_task.emit(INBOX_CHANGED_EVENT, inbox::changed_payload(&workspace_id));
            }
        }
    });
    *watch = Some(Watch {
        hosts: 1,
        task,
        listener,
    });
}

/// A host stopped sharing: stop the watcher once no host needs it.
/// Take a remote host's event listeners as it detaches. `None` once they
/// are gone: the host has already detached and given back its count on the
/// watcher, so a second detach must not call [`stop`] and take another
/// host's count.
pub(crate) fn take_attached<T>(listeners: &std::sync::Mutex<Vec<T>>) -> Option<Vec<T>> {
    let mut listeners = listeners.lock().unwrap_or_else(|e| e.into_inner());
    if listeners.is_empty() {
        return None;
    }
    Some(std::mem::take(&mut *listeners))
}

pub(crate) fn stop(app: &AppHandle) {
    let Some(runtime) = app.try_state::<InboxRuntime>() else {
        return;
    };
    let mut watch = runtime.watch.lock().unwrap_or_else(|e| e.into_inner());
    let Some(w) = watch.as_mut() else { return };
    w.hosts = w.hosts.saturating_sub(1);
    if w.hosts == 0
        && let Some(w) = watch.take()
    {
        w.task.abort();
        app.unlisten(w.listener);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::commands::chat::interaction::submit_approval_response_core;
    use crate::ipc::tests::fresh_agent_state;
    use crate::state::PendingPermission;
    use claudette::db::Database;
    use claudette::ops::inbox::is_no_longer_pending;
    use serde_json::json;

    fn pending(tool_name: &str, input: Value) -> PendingPermission {
        PendingPermission {
            child_owned: false,
            request_id: "req".into(),
            tool_name: tool_name.into(),
            original_input: input,
        }
    }

    /// An app state over a database holding workspace `w1` and one chat.
    pub(crate) fn app_state(dir: &tempfile::TempDir) -> (Arc<AppState>, String) {
        let db_path = dir.path().join("t.db");
        let chat_id = {
            let db = Database::open(&db_path).unwrap();
            db.insert_repository(&claudette::model::Repository {
                id: "r1".into(),
                path: "/r".into(),
                name: "Repo".into(),
                path_slug: "repo".into(),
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
            })
            .unwrap();
            db.insert_workspace(&claudette::model::Workspace {
                id: "w1".into(),
                repository_id: "r1".into(),
                name: "fix-bug".into(),
                branch_name: "claudette/fix-bug".into(),
                worktree_path: None,
                status: claudette::model::WorkspaceStatus::Active,
                agent_status: claudette::model::AgentStatus::Idle,
                status_line: String::new(),
                created_at: String::new(),
                sort_order: 0,
                input_values: None,
                sleeping: false,
                code_trust: claudette::model::CodeTrust::Trusted,
            })
            .unwrap();
            db.create_chat_session("w1").unwrap().id
        };
        let state = Arc::new(AppState::new(
            db_path,
            dir.path().join("wt"),
            claudette::plugin_runtime::PluginRegistry::discover(dir.path()),
        ));
        (state, chat_id)
    }

    async fn feed(state: &AppState) -> Value {
        let live = snapshot(state, true).await;
        inbox::get_inbox(&state.db_path, &live, &InboxTracker::new(), &json!({})).unwrap()
    }

    fn tool_use_ids(feed: &Value) -> Vec<&str> {
        let mut ids: Vec<&str> = feed["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["tool_use_id"].as_str().unwrap())
            .collect();
        ids.sort();
        ids
    }

    /// Prompts of a session the desktop window started are in the feed:
    /// here a Claudette MCP question and a synthetic Codex plan approval,
    /// the two kinds that wait without a live CLI (a Claude CLI prompt
    /// needs one, which tests cannot start).
    #[tokio::test]
    async fn a_desktop_started_sessions_prompt_is_in_the_feed() {
        let dir = tempfile::tempdir().unwrap();
        let (state, chat_id) = app_state(&dir);
        let mut agent = fresh_agent_state("cli", Some(7));
        agent.pending_permissions.insert(
            "tu-ask".into(),
            pending(
                "AskUserQuestion",
                json!({"questions": [{"question": "Ship it?", "options": [{"label": "Yes"}]}]}),
            ),
        );
        agent.pending_permissions.insert(
            "tu-plan".into(),
            pending(
                "ExitPlanMode",
                json!({"codexSyntheticPlan": true, "plan": "1. a\n2. b"}),
            ),
        );
        state.agents.write().await.insert(chat_id.clone(), agent);
        let _reply = state
            .register_mcp_reply("tu-ask".into(), chat_id.clone())
            .await;

        let got = feed(&state).await;
        assert_eq!(tool_use_ids(&got), ["tu-ask", "tu-plan"], "{got}");
        let items = got["needs_you"].as_array().unwrap();
        let ask = items.iter().find(|i| i["tool_use_id"] == "tu-ask").unwrap();
        assert_eq!(ask["kind"], "question");
        assert_eq!(ask["answer_method"], "submit_agent_answer");
        assert_eq!(ask["chat_session_id"], chat_id);
        assert_eq!(ask["workspace_name"], "fix-bug");
        assert_eq!(ask["questions"][0]["question"], "Ship it?");
        let plan = items
            .iter()
            .find(|i| i["tool_use_id"] == "tu-plan")
            .unwrap();
        assert_eq!(plan["kind"], "plan");
        assert_eq!(plan["step_count"], 2);
        assert_eq!(got["running"][0]["chat_session_id"], chat_id);
        assert_eq!(got["summary"]["needs_you"], 2);
    }

    /// The CLI died while blocked on prompts (ProcessExited clears the
    /// session's process but not its `pending_permissions`): the feed
    /// leaves them out, and answering one is "no longer pending".
    #[tokio::test]
    async fn prompts_of_a_dead_agent_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let (state, chat_id) = app_state(&dir);
        let mut agent = fresh_agent_state("cli", None);
        agent
            .pending_permissions
            .insert("tu-ask".into(), pending("AskUserQuestion", json!({})));
        agent.pending_permissions.insert(
            "tu-plan".into(),
            pending("ExitPlanMode", json!({"plan": "x"})),
        );
        state.agents.write().await.insert(chat_id.clone(), agent);

        let got = feed(&state).await;
        assert!(tool_use_ids(&got).is_empty(), "{got}");
        assert_eq!(got["summary"]["needs_you"], 0);

        let err = submit_approval_response_core(
            None, &state, &chat_id, "tu-plan", true, None, None, false,
        )
        .await
        .unwrap_err();
        assert!(is_no_longer_pending(&err), "not recognised: {err}");
    }

    /// The phone's main case: another client answered first. The second
    /// answer gets the desktop's real "No pending permission request" text.
    #[tokio::test]
    async fn a_prompt_answered_twice_is_no_longer_pending() {
        let dir = tempfile::tempdir().unwrap();
        let (state, chat_id) = app_state(&dir);
        let mut agent = fresh_agent_state("cli", Some(7));
        agent.pending_permissions.insert(
            "tu".into(),
            pending("ExitPlanMode", json!({"codexSyntheticPlan": true})),
        );
        state.agents.write().await.insert(chat_id.clone(), agent);

        submit_approval_response_core(None, &state, &chat_id, "tu", true, None, None, false)
            .await
            .unwrap();
        assert!(tool_use_ids(&feed(&state).await).is_empty());
        let err =
            submit_approval_response_core(None, &state, &chat_id, "tu", true, None, None, false)
                .await
                .unwrap_err();
        assert!(
            err.starts_with("No pending permission request for tool_use_id tu"),
            "{err}"
        );
        assert!(is_no_longer_pending(&err), "not recognised: {err}");
    }

    /// A prompt answered from two clients at the same moment reaches the
    /// agent once; the other answer is "no longer pending". What makes it
    /// exactly once is the hand-over of the reply channel
    /// (`take_mcp_reply_for_session`) and the pending entry's removal, both
    /// under the agents write lock. Two worker threads, released together.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_prompt_answered_twice_at_once_is_delivered_once() {
        let dir = tempfile::tempdir().unwrap();
        let (state, chat_id) = app_state(&dir);
        let mut agent = fresh_agent_state("cli", Some(7));
        agent
            .pending_permissions
            .insert("tu".into(), pending("ExitPlanMode", json!({})));
        state.agents.write().await.insert(chat_id.clone(), agent);
        let mut reply = state.register_mcp_reply("tu".into(), chat_id.clone()).await;

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let answer = |approved: bool| {
            let (state, chat_id, barrier) =
                (Arc::clone(&state), chat_id.clone(), Arc::clone(&barrier));
            tokio::spawn(async move {
                barrier.wait().await;
                submit_approval_response_core(
                    None, &state, &chat_id, "tu", approved, None, None, false,
                )
                .await
            })
        };
        let (a, b) = tokio::join!(answer(true), answer(false));
        let results = [a.unwrap(), b.unwrap()];
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        let err = results.iter().find_map(|r| r.clone().err()).unwrap();
        assert!(is_no_longer_pending(&err), "not recognised: {err}");
        assert!(reply.try_recv().is_ok(), "the agent got no answer");
        assert!(tool_use_ids(&feed(&state).await).is_empty());
    }

    /// The host wiring this area relies on: the event is forwarded to
    /// paired devices, and the watcher starts on `attach` and stops on
    /// `detach`. Removing any of the three lines fails here.
    #[test]
    fn the_remote_host_forwards_the_event_and_runs_the_watcher() {
        let source = include_str!("../remote_host.rs");
        let section = |from: &str, to: &str| -> &str {
            let start = source
                .find(from)
                .unwrap_or_else(|| panic!("{from} not found"));
            let rest = &source[start..];
            &rest[..rest.find(to).unwrap_or_else(|| panic!("{to} not found"))]
        };
        assert!(
            section("const FORWARDED_EVENTS", "];")
                .contains("claudette::ops::inbox::INBOX_CHANGED_EVENT"),
            "inbox-changed is not in FORWARDED_EVENTS"
        );
        assert!(
            section("pub fn attach(", "\n    }\n")
                .contains("crate::mobile_rpc::inbox::start(&app)"),
            "attach does not start the inbox watcher"
        );
        let detach = section("pub fn detach(", "\n    }\n");
        let (taken, stopped) = (
            detach.find("crate::mobile_rpc::inbox::take_attached(&self.listeners)"),
            detach.find("crate::mobile_rpc::inbox::stop(&self.app)"),
        );
        assert!(stopped.is_some(), "detach does not stop the inbox watcher");
        assert!(
            taken.is_some() && taken < stopped,
            "detach must stop the watcher only after taking its listeners, \
             so a second detach gives back nothing"
        );
    }

    /// Each attached host holds one count on the shared watcher. Detaching
    /// a host twice gives its count back once, so another host's feed
    /// keeps running.
    #[test]
    fn a_host_detached_twice_gives_back_one_count() {
        let (a, b) = (
            std::sync::Mutex::new(vec![1, 2]),
            std::sync::Mutex::new(vec![3]),
        );
        let mut hosts = 2;
        for listeners in [&a, &a, &a, &b] {
            if take_attached(listeners).is_some() {
                hosts -= 1;
            }
            if std::ptr::eq(listeners, &a) {
                assert_eq!(
                    hosts, 1,
                    "a repeated detach of one host took another's count"
                );
            }
        }
        assert_eq!(hosts, 0);
        assert_eq!(take_attached(&a), None);

        // A poisoned lock still detaches, once.
        let c = std::sync::Arc::new(std::sync::Mutex::new(vec![4]));
        let poison = std::sync::Arc::clone(&c);
        let _ = std::thread::spawn(move || {
            let _guard = poison.lock().unwrap();
            panic!("poison");
        })
        .join();
        assert_eq!(take_attached(&c), Some(vec![4]));
        assert_eq!(take_attached(&c), None);
    }
}
