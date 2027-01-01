//! The app's side of `claudette::workflow::workspace_turn`: what every turn
//! start of the app asks, and the watcher that gives turns back.

use std::time::Duration;

use claudette::workflow::workspace_turn::{Closing, Editor, InUse, Live, StartedTurn};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::{CmdResult, RUNTIME, executor, internal};
use crate::agents::liveness;
use crate::commands::chat::background_stop;
use crate::state::AppState;

/// Emitted with [`WorkspaceTurnChanged`] when a bot that edits files begins or
/// is done.
const WORKSPACE_TURN_CHANGED_EVENT: &str = "workspace-turn-changed";

/// How soon a turn that another process gave back is noticed. For this one's
/// own, [`may_be_free`] and the executor say so at once.
const SAFETY_NET: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize)]
struct WorkspaceTurnChanged<'a> {
    workspace_id: &'a str,
}

/// Something in the workspace may let a waiting bot begin. `AppState.agents`
/// calls it for everything an agent stops doing.
pub(crate) fn may_be_free(workspace_id: &str) {
    RUNTIME.turns.changed(workspace_id);
}

/// Every session with a live agent entry.
pub(crate) async fn live_sessions(state: &AppState) -> Live {
    let agents = state.agents.read().await;
    let live = agents.iter().map(|(id, s)| (id.clone(), liveness(s)));
    live.collect()
}

/// Ask for a turn in the session, before anything is saved or sent for it.
/// Keep the result until `AppState.agents` shows the turn. Never call it while
/// holding that lock.
pub(crate) async fn begin_turn(
    state: &AppState,
    chat_session_id: &str,
) -> Result<StartedTurn, String> {
    let live = live_sessions(state);
    let begun = RUNTIME.turns.begin(&state.db_path, chat_session_id, live);
    begun.await.map_err(String::from)
}

/// [`begin_turn`] for a turn that the process `pid` of the session began by
/// itself, so that it can only be stopped. After `None` that process is gone,
/// and the caller must not go on as if there was a turn. An editing bot waits
/// for background tasks and Remote Control, so there should be none while it
/// works.
pub(crate) async fn begin_observed_turn(
    app: &AppHandle,
    chat_session_id: &str,
    pid: u32,
) -> Option<StartedTurn> {
    match begin_turn(&app.state::<AppState>(), chat_session_id).await {
        Ok(turn) => Some(turn),
        Err(e) => {
            tracing::warn!(target: "claudette::workflow", chat_session_id, error = %e, "stopping a turn that began while a bot edits files");
            background_stop::end_process(app, chat_session_id, pid).await;
            None
        }
    }
}

/// Hold back new turns in the workspace if nothing works in it: see
/// `claudette::workflow::workspace_turn::WorkspaceTurns::close_if_idle`.
pub(crate) async fn close_if_idle(
    state: &AppState,
    workspace_id: &str,
    working: impl Future<Output = Result<(), InUse>> + Send,
) -> Result<Closing, InUse> {
    let turns = &RUNTIME.turns;
    turns
        .close_if_idle(&state.db_path, workspace_id, working)
        .await
}

/// Waits for the next moment at which a bot may be done.
struct NextTry(tokio::sync::watch::Receiver<u64>);

impl NextTry {
    /// Call it before each try, so that a bot that is done right after a
    /// refusal is not missed.
    fn trying(&mut self) {
        self.0.borrow_and_update();
    }

    async fn after_refusal(&mut self) {
        // The bot may be another process's, which tells nobody here.
        let _ = tokio::time::timeout(SAFETY_NET, self.0.changed()).await;
    }
}

/// [`begin_turn`], waiting for as long as a bot edits files.
pub(crate) async fn wait_for_turn(state: &AppState, chat_session_id: &str) -> Option<StartedTurn> {
    let mut next = NextTry(RUNTIME.turns.freed());
    loop {
        next.trying();
        match begin_turn(state, chat_session_id).await {
            Ok(turn) => return Some(turn),
            Err(e) if claudette::workflow::workspace_turn::is_workspace_busy(&e) => {
                next.after_refusal().await;
            }
            Err(e) => {
                tracing::warn!(target: "claudette::workflow", chat_session_id, error = %e, "a turn was dropped");
                return None;
            }
        }
    }
}

/// Send again for as long as a bot edits files in the workspace. For a sender
/// that has nobody to give the refusal to.
pub(crate) async fn retry_while_busy<F>(send: impl Fn() -> F) -> Result<(), String>
where
    F: Future<Output = Result<(), String>>,
{
    retry_at(NextTry(RUNTIME.turns.freed()), send).await
}

async fn retry_at<F>(mut next: NextTry, send: impl Fn() -> F) -> Result<(), String>
where
    F: Future<Output = Result<(), String>>,
{
    loop {
        next.trying();
        match send().await {
            Err(e) if claudette::workflow::workspace_turn::is_workspace_busy(&e) => {
                next.after_refusal().await;
            }
            done => return done,
        }
    }
}

/// The bot that edits files in the workspace now, if one does.
pub(crate) async fn workspace_editor(
    state: &AppState,
    workspace_id: &str,
) -> Result<Option<Editor>, String> {
    let live = live_sessions(state);
    let editor = RUNTIME.turns.editor(&state.db_path, workspace_id, live);
    editor.await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_workspace_turn(
    workspace_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Option<Editor>> {
    workspace_editor(&state, &workspace_id)
        .await
        .map_err(internal)
}

pub(super) fn emit_turn_changed(app: &AppHandle, workspace_id: &str) {
    let _ = app.emit(
        WORKSPACE_TURN_CHANGED_EVENT,
        &WorkspaceTurnChanged { workspace_id },
    );
    // Scheduled prompts that were held back are due.
    app.state::<AppState>().scheduler_notify.notify_one();
}

/// Looks after the bots that edit files until the app shuts down. Every way a
/// turn can end is seen by `AppState.agents` or the executor, so none needs a
/// call of its own.
pub(super) fn start_watcher(app: &AppHandle) {
    let executor = executor(app);
    tauri::async_runtime::spawn(async move { executor.watch_turns(SAFETY_NET).await });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use claudette::workflow::workspace_turn::WORKSPACE_BUSY;

    /// What a monitored task said reaches its agent after the bot is done, and
    /// any other failure is not tried again.
    #[tokio::test]
    async fn a_send_without_an_owner_waits_for_the_bot() {
        let began = std::time::Instant::now();
        for (last, expected) in [(Ok(()), Ok(())), (Err("gone"), Err("gone".to_string()))] {
            let tries = AtomicUsize::new(0);
            let (freed, next) = tokio::sync::watch::channel(0);
            let sent = super::retry_at(super::NextTry(next), || {
                std::future::ready(match tries.fetch_add(1, Ordering::SeqCst) {
                    0 => {
                        // The bot is done right after the refusal.
                        freed.send_replace(1);
                        Err(format!("{WORKSPACE_BUSY} the bot is editing files"))
                    }
                    _ => last.map_err(String::from),
                })
            });
            assert_eq!(sent.await, expected);
            assert_eq!(tries.load(Ordering::SeqCst), 2);
        }
        // Not found by the safety net.
        assert!(began.elapsed() < super::SAFETY_NET / 2);
        let monitor = include_str!("../../agent_mcp_sink.rs");
        let tailer = &monitor[monitor.find("fn spawn_monitor_tailer(").unwrap()..];
        let send = tailer.find("dispatch_prompt_to_session(").unwrap();
        assert!(tailer[..send].contains("turn::retry_while_busy("));
    }

    /// Every place of the app that starts a turn, or lets one start, and where
    /// it asks. A new one has to be added here, with its own question.
    #[test]
    fn every_turn_start_asks_whose_turn_it_is() {
        let code = |text: &'static str| text.split("#[cfg(test)]\nmod tests").next().unwrap();
        let count = |source: &str, call: &str| source.matches(call).count();
        let starts = [
            ".send_turn(",
            ".send_turn_with_uuid(",
            ".start_compact(",
            ".steer_user_message(",
        ];
        let send = code(include_str!("../chat/send.rs"));
        let background = code(include_str!("../chat/send/background_tasks.rs"));
        let detached = code(include_str!("../chat/send/detached_turns.rs"));
        let remote = code(include_str!("../chat/remote_control.rs"));

        // The steer asks before it saves anything, and so does the send.
        let body = |source: &'static str, from: &str| &source[source.find(from).unwrap()..];
        let steer = body(send, "pub async fn steer_queued_chat_message(");
        let ask = steer.find("turn::begin_turn(").unwrap();
        assert!(ask < steer.find("prepare_user_send(").unwrap());
        let chat = body(send, "pub async fn send_chat_message(");
        let ask = chat.find("turn::begin_turn(").unwrap();
        for later in [
            "wake_workspace_inner(",
            "on_owner_send(",
            "persist_user_send(",
        ] {
            assert!(ask < chat.find(later).unwrap(), "{later}");
        }
        // And holds the turn until the live session shows it.
        let live = chat.find("session.active_pid = Some(spawned_pid)").unwrap();
        assert!(live < chat.find("drop(begun);").unwrap());
        assert_eq!(count(send, "turn::begin_turn("), 2);
        // And saves the process before it gets the message, kept or new.
        let sends: Vec<_> = chat.split(".send_turn_with_uuid(").collect();
        assert_eq!(sends.len(), 4);
        for (i, to) in ["Kept(reuse_pid)", "New(ps.pid())", "New(ps.pid())"]
            .iter()
            .enumerate()
        {
            let named = sends[i].rfind(&format!("let to = SendTo::{to};")).unwrap();
            let between: String = sends[i][named..].split_whitespace().collect();
            let compact = "letsend=async{ifis_native_compact{ps.start_compact().await}else{ps";
            assert!(between.ends_with(compact), "{between}");
            let end = sends[i + 1].find("send_to_agent(").unwrap();
            assert_eq!(count(&sends[i + 1][..end], ".await"), 1);
        }
        assert_eq!(count(chat, "to, send).await"), 3);

        let ask = background.find("turn::wait_for_turn(").unwrap();
        assert!(ask < background.find(".send_turn_with_uuid(").unwrap());
        assert_eq!(
            starts.iter().map(|s| count(background, s)).sum::<usize>(),
            1
        );
        assert_eq!(count(detached, "turn::begin_observed_turn("), 1);
        assert_eq!(count(remote, "turn::begin_observed_turn("), 1);
        // One that was refused is over: neither goes on to mark it as live.
        for (source, leaves) in [(detached, "return false;"), (remote, "break;")] {
            let observed = body(source, "let Some(_begun) =");
            let (ask, after) = observed.split_once("};").unwrap();
            assert!(ask.contains("turn::begin_observed_turn(") && ask.contains(leaves));
            assert!(after.contains("active_pid = Some(pid)"));
        }
        let observed = body(remote, "let Some(_begun) =");
        assert!(observed.contains("insert_chat_message(&msg)"));
        let enable = remote.find("turn::begin_turn(").unwrap();
        assert!(
            enable
                < remote
                    .find("ensure_persistent_session_for_remote_control(\n")
                    .unwrap()
        );

        // Claudette Chat doesn't ask, as its turns are not in a workspace: every
        // backend starts in the app's own folder, and read-only. Claude Code
        // goes by the tools it may use, the others by their permission level.
        let app_chat = code(include_str!("../app_chat/runner.rs"));
        let app_chat: String = app_chat.split_whitespace().collect();
        let others = count(&app_chat, "AgentBackendRuntimeHarness::") - 1;
        for (text, times) in [
            // To the session it kept, and to a new one.
            (".send_turn_with_uuid(", 2),
            (
                r#"fnapp_chat_cwd(db_path:&Path)->PathBuf{db_path.parent().unwrap_or_else(||Path::new(".")).join("app-chat-cwd")}"#,
                1,
            ),
            ("letcwd=", 1),
            ("letcwd=app_chat_cwd(&state.db_path);", 1),
            ("start_app_chat_session(", 2),
            ("start_app_chat_session(&cwd,", 1),
            ("start_persistent(", 1),
            (
                "start_persistent(PersistentSessionStart{working_dir:cwd,",
                1,
            ),
            ("start_with_options(", others),
            ("start_with_options(cwd,", others),
            ("letallowed_tools=", 1),
            ("letallowed_tools=app_chat_allowed_tools();", 1),
            ("is_resume:false,allowed_tools,", 1),
            ("PermissionLevel::Readonly,", others),
        ] {
            assert_eq!(count(&app_chat, text), times, "Claudette Chat: {text}");
        }
        use claudette::permissions::{
            app_chat_allowed_tools, ask_rules_for, ask_rules_for_session,
        };
        let tools = app_chat_allowed_tools();
        let every_write_tool = ask_rules_for_session(true, &tools);
        assert_eq!(ask_rules_for(&tools), every_write_tool);

        // Nothing else in the app reaches an agent.
        fn files(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, found);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    found.push(path);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = Vec::new();
        files(&src, &mut all);
        let known = [
            "commands/chat/send.rs",
            "commands/chat/send/background_tasks.rs",
            "commands/workflow/turn.rs",
            // Not in a workspace: see above.
            "commands/app_chat/runner.rs",
        ]
        .map(std::path::Path::new);
        for path in all {
            // Claudette Chat runs in a folder of its own, never in a
            // workspace, so it has no turn to wait for.
            if path.ends_with("app_chat/runner.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.strip_prefix(&src).unwrap();
            let found = starts.iter().any(|s| text.contains(s));
            assert!(!found || known.contains(&name), "{path:?} starts a turn");
        }
    }
}
