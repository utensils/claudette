//! What becomes of a session whose agent could not sign in.

use claudette::agent;
use claudette::agent::background::AgentBackgroundTaskEvent;
use claudette::db::Database;
use tauri::{AppHandle, Manager};

use crate::commands::chat::background_stop;
use crate::state::AppState;

/// Drop the session's agent `spawned_pid`, so that the next turn starts a new
/// one that signs in again. An editing bot's agent ends with everything it
/// started, and only then does its session count as idle.
pub(super) async fn reset_persistent_session_after_auth_failure(
    app: &AppHandle,
    chat_session_id: &str,
    spawned_pid: u32,
) {
    let state = app.state::<AppState>();
    let Some(stopped) = reset(&state, chat_session_id, spawned_pid).await else {
        return;
    };
    background_stop::show_stopped(app, stopped);
    crate::tray::rebuild_tray(app);
}

/// `None` when the agent is no longer the session's.
async fn reset(
    state: &AppState,
    chat_session_id: &str,
    spawned_pid: u32,
) -> Option<Vec<AgentBackgroundTaskEvent>> {
    let (pid_to_stop, of_bot, ended_sid) = {
        let mut agents = state.agents.write().await;
        let session = agents.get_mut(chat_session_id)?;
        let owns_spawned_process = session.active_pid == Some(spawned_pid)
            || session
                .persistent_session
                .as_ref()
                .is_some_and(|ps| ps.pid() == spawned_pid);
        // A Stop that is ending it needs the agent to find its commands.
        if !owns_spawned_process || session.teardown.is_running() {
            return None;
        }

        let pid = session
            .persistent_session
            .as_ref()
            .map(|ps| ps.pid())
            .or(session.active_pid);
        let ended_sid = (!session.session_id.is_empty()).then(|| session.session_id.clone());
        let of_bot =
            background_stop::take_from_editing_bot(&state.db_path, chat_session_id, session);
        session.active_pid = None;
        session.persistent_session = None;
        session.session_id = uuid::Uuid::new_v4().to_string();
        session.turn_count = 0;
        session.claude_remote_control = crate::state::ClaudeRemoteControlStatus::disabled();
        session.claude_remote_control_monitor_pid = None;
        session.mcp_bridge = None;
        // The CLI process (and any background tasks it owned) is about to be
        // killed, so their terminal notifications can never arrive. Drop the
        // tracking state or it leaks as phantom entries — perpetual
        // `IdleWithBackground`, and (with the continue-on-timeout wake) a wake
        // that spins forever against a task that will never complete.
        // A bot's are killed below, and count until then.
        if of_bot.is_none() {
            session.forget_background_tasks();
        }
        (pid, of_bot, ended_sid)
    };

    if let Ok(db) = Database::open(&state.db_path) {
        if let Some(sid) = ended_sid.as_deref() {
            let _ = db.end_agent_session(sid, claudette::model::EndReason::Error);
        }
        let _ = db.clear_chat_session_state(chat_session_id);
    }
    if let Some(taken) = of_bot {
        return Some(background_stop::end_taken(state, chat_session_id, taken).await);
    }
    if let Some(pid) = pid_to_stop
        && let Err(err) = agent::stop_agent(pid).await
    {
        tracing::warn!(
            target: "claudette::chat",
            pid,
            error = %err,
            "failed to stop Claude process after auth failure"
        );
    }
    Some(Vec::new())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::commands::chat::background_stop::tests::{
        agent_with_command, alive, bot_at_work, busy_is_over, gone,
    };

    #[tokio::test]
    async fn a_bot_that_cannot_sign_in_ends_with_its_commands() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir, bot) = bot_at_work(&mut agent).await;
        let pid = agent.id().unwrap();
        assert!(reset(&state, &bot, pid + 1).await.is_none());
        assert!(alive(command));

        // Not while a Stop is about to end it with its commands.
        let stop = state.agents.read().await[&bot].teardown.begin("w1");
        assert!(reset(&state, &bot, pid).await.is_none());
        let agents = state.agents.read().await;
        assert!(agents[&bot].persistent_session.is_some());
        drop((agents, stop));

        let end = reset(&state, &bot, pid);
        tokio::pin!(end);
        let brief = Duration::from_millis(250);
        assert!(tokio::time::timeout(brief, &mut end).await.is_err());
        // The workspace is not free yet.
        assert!(alive(command) && !busy_is_over(&state, &bot).await);
        let events = end.await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].status, "stopped");
        assert_eq!(events[0].task_id, "task");
        assert!(gone(&mut agent, command).await);
        assert!(busy_is_over(&state, &bot).await);
        // The next turn signs in again, in a new conversation.
        let agents = state.agents.read().await;
        let session = &agents[&bot];
        assert!(session.persistent_session.is_none() && session.turn_count == 0);
        assert!(session.session_id != "sid" && session.running_background_tasks.is_empty());
    }

    /// Only its agent is ended, as before.
    #[tokio::test]
    async fn an_ordinary_chat_that_cannot_sign_in_keeps_its_commands() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir, bot) = bot_at_work(&mut agent).await;
        let mut agents = state.agents.write().await;
        let session = agents.remove(&bot).unwrap();
        agents.insert("ordinary".into(), session);
        drop(agents);
        let pid = agent.id().unwrap();
        assert!(reset(&state, "ordinary", pid).await.unwrap().is_empty());
        assert!(busy_is_over(&state, "ordinary").await);
        agent.wait().await.unwrap();
        assert!(alive(command));
        crate::subprocess_cleanup::kill_processes_with_descendants(&[command], 0);
    }
}
