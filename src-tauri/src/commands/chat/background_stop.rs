//! End what an agent left running in the background once its turn is over.
//!
//! The ordinary Stop is about the turn: it interrupts it and leaves background
//! commands alone. A bot that edits files must not keep a workspace for as
//! long as a dev server it started runs, so its background work has to end.

use claudette::agent::background::{AgentBackgroundTaskEvent, AgentBackgroundTaskEventKind};
use claudette::db::Database;
use claudette::model::EndReason;
use tauri::{AppHandle, Emitter, Manager};

use crate::state::{AgentSessionState, AppState, ClaudeRemoteControlStatus};

/// How long the processes get to end by themselves.
const GRACE_MS: u64 = 500;

/// End the session's background tasks, and tell the windows.
pub(crate) async fn stop_background(app: &AppHandle, chat_session_id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let stopped = end_background_work(&state, chat_session_id).await?;
    if stopped.is_empty() {
        return Ok(());
    }
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    for task_id in stopped {
        let status = db.update_agent_task_terminal_tab_status(
            chat_session_id,
            &task_id,
            "stopped",
            Some("Stopped when the bot was done"),
            None,
        );
        if let Err(e) = status {
            tracing::warn!(target: "claudette::chat", chat_session_id, error = %e, "could not mark a task as stopped");
        }
        if let Ok(Some(tab)) = db.get_terminal_tab_by_agent_task(chat_session_id, &task_id) {
            let event = AgentBackgroundTaskEvent {
                kind: AgentBackgroundTaskEventKind::Status,
                workspace_id: tab.workspace_id.clone(),
                chat_session_id: chat_session_id.to_string(),
                tab,
            };
            let _ = app.emit("agent-background-task", &event);
        }
    }
    crate::tray::rebuild_tray(app);
    Ok(())
}

/// Whether the session belongs to a bot that edits files.
pub(super) fn is_editing_bot(db: &Database, chat_session_id: &str) -> bool {
    claudette::workflow::executor::session_bot(db, chat_session_id)
        .is_ok_and(|access| access.is_some_and(|a| a.edits_files()))
}

/// Keep a session whose turn was just taken from counting as idle, until its
/// processes are gone and [`AgentSessionState::forget_background_tasks`] says
/// so. If that never happens, the bot's watcher ends the session.
pub(super) fn mark_ending(session: &mut AgentSessionState) {
    session.background_wake_active = true;
}

/// The session's process is gone or about to be: the next turn starts a new
/// one.
pub(super) fn drop_process(session: &mut AgentSessionState) {
    session.persistent_session = None;
    session.claude_remote_control = ClaudeRemoteControlStatus::disabled();
    session.claude_remote_control_monitor_pid = None;
    session.mcp_bridge = None;
}

/// Kill the processes with everything they started. A plain kill of an agent
/// leaves the commands it runs behind on Unix.
pub(super) async fn kill_trees(roots: Vec<u32>) -> Result<(), String> {
    let roots: Vec<i32> = roots.into_iter().map(|pid| pid as i32).collect();
    tokio::task::spawn_blocking(move || {
        crate::subprocess_cleanup::kill_processes_with_descendants(&roots, GRACE_MS);
    })
    .await
    .map_err(|e| e.to_string())
}

/// Kill the session's idle agent process with everything it started, and
/// return the tasks that ended with it. Does nothing while a turn is in
/// flight. The conversation is kept: the next turn resumes it in a new
/// process.
///
/// The tasks count as running until their processes are gone, so the workspace
/// is not given to somebody else too early.
async fn end_background_work(
    state: &AppState,
    chat_session_id: &str,
) -> Result<Vec<String>, String> {
    let (roots, tasks, ended) = {
        let mut agents = state.agents.write().await;
        let Some(session) = agents.get_mut(chat_session_id) else {
            return Ok(Vec::new());
        };
        if session.active_pid.is_some()
            || (session.running_background_tasks.is_empty() && !session.background_wake_active)
        {
            return Ok(Vec::new());
        }
        let agent = session.persistent_session.as_ref().map(|ps| ps.pid());
        let monitor = session.claude_remote_control_monitor_pid;
        let roots: Vec<u32> = [agent, monitor].into_iter().flatten().collect();
        drop_process(session);
        let tasks: Vec<String> = session.running_background_tasks.iter().cloned().collect();
        (roots, tasks, session.session_id.clone())
    };
    let killed = kill_trees(roots).await;

    if let Some(session) = state.agents.write().await.get_mut(chat_session_id) {
        if session.persistent_session.is_none() {
            session.forget_background_tasks();
        } else {
            // A new turn began in this tab meanwhile. Its tasks are its own.
            for task in &tasks {
                session.running_background_tasks.remove(task);
                session.background_task_output_paths.remove(task);
            }
        }
    }
    if !ended.is_empty()
        && let Ok(db) = Database::open(&state.db_path)
    {
        // The turn was over, as for a chat that is put to sleep.
        let _ = db.end_agent_session(&ended, EndReason::for_sleep(false));
    }
    killed.map(|()| tasks)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Stdio};
    use std::sync::Arc;

    use claudette::agent::{AgentSession, CodexAppServerSession};
    use claudette::plugin_runtime::PluginRegistry;

    use super::*;
    use crate::commands::chat::lifecycle::{take_stop_snapshot, tests::fresh_session};

    /// An agent process with a command in the background, and that command.
    fn agent_with_command() -> (Child, i32) {
        let mut agent = claudette::process::std_command("/bin/sh")
            .args(["-c", "sleep 600 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(agent.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        (agent, line.trim().parse().unwrap())
    }

    fn alive(pid: i32) -> bool {
        unsafe { libc::kill(pid, 0) == 0 }
    }

    async fn state_with(agent: u32) -> (AppState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        Database::open(&path).unwrap();
        let plugins = PluginRegistry::discover(dir.path());
        let state = AppState::new(path, dir.path().join("worktrees"), plugins);
        let mut session = fresh_session("sid", 3, None);
        session.persistent_session = Some(Arc::new(AgentSession::from_codex_app_server(
            CodexAppServerSession::new_for_test(agent),
        )));
        session.running_background_tasks.insert("task".into());
        let mut agents = state.agents.write().await;
        agents.insert("chat".into(), session);
        drop(agents);
        (state, dir)
    }

    async fn idle(state: &AppState) -> bool {
        crate::commands::workflow::turn::live_sessions(state).await["chat"].idle()
    }

    #[tokio::test]
    async fn a_session_with_only_background_work_is_ended() {
        let (mut agent, command) = agent_with_command();
        let (state, _dir) = state_with(agent.id()).await;
        // The ordinary Stop has nothing to interrupt or kill here.
        let mut agents = state.agents.write().await;
        let (_, interrupt, pid, _) = take_stop_snapshot(agents.get_mut("chat").unwrap());
        assert!(interrupt.is_none() && pid.is_none());
        drop(agents);
        assert!(!idle(&state).await && alive(command));

        let stopped = end_background_work(&state, "chat").await.unwrap();
        assert_eq!(stopped, ["task"]);
        // Both were killed; the command is reaped by init, soon after.
        for _ in 0..50 {
            if agent.try_wait().unwrap().is_some() && !alive(command) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let ended = agent.try_wait().unwrap().is_some() && !alive(command);
        crate::subprocess_cleanup::kill_processes_with_descendants(&[command], 0);
        assert!(ended, "the agent and its command are gone");
        assert!(idle(&state).await);
        let agents = state.agents.read().await;
        let session = &agents["chat"];
        assert!(session.persistent_session.is_none());
        // The conversation goes on with the next turn.
        assert_eq!(
            (session.session_id.as_str(), session.turn_count),
            ("sid", 3)
        );
        drop(agents);
        assert!(
            end_background_work(&state, "chat")
                .await
                .unwrap()
                .is_empty()
        );
    }

    /// Stop during a turn: an editing bot's session counts as working until
    /// the commands of the turn are gone too.
    #[tokio::test]
    async fn a_stopped_turn_ends_with_its_commands() {
        let (mut agent, command) = agent_with_command();
        let (state, _dir) = state_with(agent.id()).await;
        let mut agents = state.agents.write().await;
        let session = agents.get_mut("chat").unwrap();
        session.running_background_tasks.clear();
        session.active_pid = Some(agent.id());
        let (_, _, pid, _) = take_stop_snapshot(session);
        mark_ending(session);
        drop(agents);
        assert!(!idle(&state).await);

        kill_trees(vec![pid.unwrap()]).await.unwrap();
        for _ in 0..50 {
            if agent.try_wait().unwrap().is_some() && !alive(command) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let ended = agent.try_wait().unwrap().is_some() && !alive(command);
        crate::subprocess_cleanup::kill_processes_with_descendants(&[command], 0);
        assert!(ended);

        // The app's Stop needs a running app, so read that it does the same,
        // and in this order.
        let source = include_str!("lifecycle.rs");
        let stop = &source[source.find("pub async fn stop_agent(").unwrap()..];
        let stop = &stop[..stop.find("pub async fn reset_agent_session(").unwrap()];
        let mut from = 0;
        for step in [
            "background_stop::is_editing_bot(",
            "take_stop_snapshot(session)",
            "background_stop::mark_ending(session)",
            "commands::workflow::on_user_stop(",
            ".filter(|_| !whole_tree)",
            "background_stop::kill_trees(vec![pid])",
            "session.forget_background_tasks()",
            "background_stop::drop_process(session)",
        ] {
            from += stop[from..].find(step).unwrap_or_else(|| panic!("{step}"));
        }
    }

    #[tokio::test]
    async fn a_turn_in_flight_is_left_alone() {
        let (mut agent, command) = agent_with_command();
        let (state, _dir) = state_with(agent.id()).await;
        let mut agents = state.agents.write().await;
        agents.get_mut("chat").unwrap().active_pid = Some(agent.id());
        drop(agents);
        assert!(
            end_background_work(&state, "chat")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(alive(command));
        assert!(
            !state.agents.read().await["chat"]
                .running_background_tasks
                .is_empty()
        );
        crate::subprocess_cleanup::kill_processes_with_descendants(&[agent.id() as i32], 0);
        agent.wait().unwrap();
    }
}
