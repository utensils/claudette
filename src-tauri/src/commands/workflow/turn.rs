//! The app's side of `claudette::workflow::workspace_turn`: what every turn
//! start of the app asks, and the watcher that gives turns back.

use std::time::Duration;

use claudette::agent_host::{LivenessInput, SessionLiveness};
use claudette::workflow::workspace_turn::{Editor, Live, StartedTurn};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::{CmdResult, RUNTIME, executor, internal};
use crate::commands::factory::host::TauriHost;
use crate::state::{AppState, ClaudeRemoteControlLifecycle};

/// Emitted with [`WorkspaceTurnChanged`] when a bot that edits files begins or
/// is done.
const WORKSPACE_TURN_CHANGED_EVENT: &str = "workspace-turn-changed";

/// How soon a bot notices that the workspace is idle, and everybody else that
/// a bot is done.
const LOOK_EVERY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize)]
struct WorkspaceTurnChanged<'a> {
    workspace_id: &'a str,
}

/// Every session with a live agent entry.
pub(crate) async fn live_sessions(state: &AppState) -> Live {
    let agents = state.agents.read().await;
    let live = agents.iter().map(|(id, s)| {
        let input = LivenessInput {
            active_pid: s.active_pid,
            needs_attention: s.needs_attention,
            running_background_tasks: s.running_background_tasks.len(),
            background_wake_active: s.background_wake_active || s.teardown.is_running(),
            steer_capable: s
                .persistent_session
                .as_ref()
                .is_some_and(|p| p.capabilities().steer_turn),
            remote_control: matches!(
                s.claude_remote_control.state,
                ClaudeRemoteControlLifecycle::Enabling
                    | ClaudeRemoteControlLifecycle::Ready
                    | ClaudeRemoteControlLifecycle::Connected
                    | ClaudeRemoteControlLifecycle::Reconnecting
            ),
        };
        (id.clone(), SessionLiveness::of(input))
    });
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

/// [`begin_turn`] for a turn that an agent began by itself, so that it can only
/// be stopped. An editing bot waits for background tasks and Remote Control, so
/// there should be none while it works.
pub(crate) async fn begin_observed_turn(
    app: &AppHandle,
    chat_session_id: &str,
) -> Option<StartedTurn> {
    match begin_turn(&app.state::<AppState>(), chat_session_id).await {
        Ok(turn) => Some(turn),
        Err(e) => {
            tracing::warn!(target: "claudette::workflow", chat_session_id, error = %e, "stopping a turn that began while a bot edits files");
            let host = TauriHost::for_app(app);
            let session = chat_session_id.to_string();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = host.stop_agent(&session).await {
                    tracing::warn!(target: "claudette::workflow", chat_session_id = %session, error = %e, "could not stop it");
                }
            });
            None
        }
    }
}

/// [`begin_turn`], waiting for as long as a bot edits files.
pub(crate) async fn wait_for_turn(state: &AppState, chat_session_id: &str) -> Option<StartedTurn> {
    loop {
        match begin_turn(state, chat_session_id).await {
            Ok(turn) => return Some(turn),
            Err(e) if claudette::workflow::workspace_turn::is_workspace_busy(&e) => {
                tokio::time::sleep(LOOK_EVERY).await;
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
    loop {
        match send().await {
            Err(e) if claudette::workflow::workspace_turn::is_workspace_busy(&e) => {
                tokio::time::sleep(LOOK_EVERY).await;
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

/// Looks after the bots that edit files, for as long as there are any. Every
/// way a turn can end is seen here, so none needs a call of its own.
pub(super) fn start_watcher(app: &AppHandle) {
    let executor = executor(app);
    tauri::async_runtime::spawn(async move {
        loop {
            if RUNTIME.turns.in_use() {
                // On its own task: a bot that is starting must not hold up the
                // release of another workspace.
                let look = executor.clone();
                tauri::async_runtime::spawn(async move {
                    look.settle_turns(chrono::Utc::now()).await;
                });
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use claudette::workflow::workspace_turn::WORKSPACE_BUSY;

    /// What a monitored task said reaches its agent after the bot is done, and
    /// any other failure is not tried again.
    #[tokio::test]
    async fn a_send_without_an_owner_waits_for_the_bot() {
        for (last, expected) in [(Ok(()), Ok(())), (Err("gone"), Err("gone".to_string()))] {
            let tries = AtomicUsize::new(0);
            let sent = super::retry_while_busy(|| {
                std::future::ready(match tries.fetch_add(1, Ordering::SeqCst) {
                    0 => Err(format!("{WORKSPACE_BUSY} the bot is editing files")),
                    _ => last.map_err(String::from),
                })
            });
            assert_eq!(sent.await, expected);
            assert_eq!(tries.load(Ordering::SeqCst), 2);
        }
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

        let ask = background.find("turn::wait_for_turn(").unwrap();
        assert!(ask < background.find(".send_turn_with_uuid(").unwrap());
        assert_eq!(
            starts.iter().map(|s| count(background, s)).sum::<usize>(),
            1
        );
        assert_eq!(count(detached, "turn::begin_observed_turn("), 1);
        assert_eq!(count(remote, "turn::begin_observed_turn("), 1);
        let enable = remote.find("turn::begin_turn(").unwrap();
        assert!(
            enable
                < remote
                    .find("ensure_persistent_session_for_remote_control(\n")
                    .unwrap()
        );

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
        let known = ["send.rs", "background_tasks.rs", "turn.rs"];
        for path in all {
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path.file_name().unwrap().to_str().unwrap();
            let found = starts.iter().any(|s| text.contains(s));
            assert!(!found || known.contains(&name), "{path:?} starts a turn");
        }
    }
}
