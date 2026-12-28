//! After a login, the agents that still hold the old credentials are ended.

use claudette::agent::AgentHarnessKind;
use claudette::model::EndReason;
use tauri::{AppHandle, Manager};

use crate::commands::chat::background_stop::{Ending, end_editing_bot, only_editing_bots};
use crate::commands::workflow;
use crate::state::AppState;

/// End every persistent agent of this kind, so that the next turn starts one
/// with the new credentials. `login` is the command that was run, for the log.
///
/// The bots that edit files are stopped as by the Stop button: their commands
/// must be gone before the workspace is given to somebody else.
pub(super) async fn drop_agents(app: &AppHandle, kind: AgentHarnessKind, login: &'static str) {
    let state = app.state::<AppState>();
    let (stale_pids, bots) = drop_chats(&state, kind, login).await;
    // Lock released, now end the subprocesses.
    for (chat_session_id, pid) in stale_pids {
        if let Err(err) = claudette::agent::stop_agent_graceful(pid).await {
            tracing::warn!(
                target: "claudette::agent",
                chat_session_id = %chat_session_id,
                pid,
                error = %err,
                login,
                "failed to stop a stale agent after the login"
            );
        }
    }
    for bot in bots {
        workflow::on_user_stop(app, &bot).await;
        end_editing_bot(app, &bot, Ending::MayGoOn, |mid_turn| match mid_turn {
            true => EndReason::Stopped,
            false => EndReason::Completed,
        })
        .await;
    }
    crate::tray::rebuild_tray(app);
}

/// Take the agents of this kind from their chats, and return them for the
/// kill. The sessions of editing bots are left as they are and returned apart.
async fn drop_chats(
    state: &AppState,
    kind: AgentHarnessKind,
    login: &'static str,
) -> (Vec<(String, u32)>, Vec<String>) {
    let mut agents = state.agents.write().await;
    let mut stale: Vec<(String, u32)> = agents
        .iter()
        .filter_map(|(id, session)| {
            let process = session.persistent_session.as_ref()?;
            (process.kind() == kind).then(|| (id.clone(), process.pid()))
        })
        .collect();
    if stale.is_empty() {
        return (stale, Vec::new());
    }
    let sessions = stale.iter().map(|(id, _)| id.clone()).collect();
    let bots = only_editing_bots(&state.db_path, sessions);
    stale.retain(|(id, _)| !bots.contains(id));
    for (chat_session_id, pid) in &stale {
        tracing::info!(
            target: "claudette::agent",
            chat_session_id = %chat_session_id,
            pid,
            login,
            "dropping a persistent session after the login so the next turn picks up fresh tokens"
        );
        if let Some(session) = agents.get_mut(chat_session_id) {
            session.persistent_session = None;
            session.active_pid = None;
        }
    }
    (stale, bots)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::sync::Arc;

    use claudette::agent::{AgentSession, CodexAppServerSession};

    use super::*;
    use crate::commands::chat::background_stop::tests::{agent_with_command, bot_at_work, gone};
    use crate::commands::chat::lifecycle::tests::fresh_session;

    /// The bot keeps its process, so that it can be ended with its commands.
    #[tokio::test]
    async fn a_login_leaves_editing_bots_to_their_own_teardown() {
        let (mut agent, command) = agent_with_command().await;
        let (state, _dir, bot) = bot_at_work(&mut agent).await;
        let mut chat = fresh_session("sid", 1, Some(4242));
        chat.persistent_session = Some(Arc::new(AgentSession::from_codex_app_server(
            CodexAppServerSession::new_for_test(4242),
        )));
        state.agents.write().await.insert("chat".into(), chat);

        let other = drop_chats(&state, AgentHarnessKind::AntigravityAcp, "agy").await;
        assert_eq!(other, (Vec::new(), Vec::new()));
        let taken = drop_chats(&state, AgentHarnessKind::CodexAppServer, "codex").await;
        assert_eq!(taken, (vec![("chat".into(), 4242)], vec![bot.clone()]));
        let agents = state.agents.read().await;
        let (chat, of_bot) = (&agents["chat"], &agents[&bot]);
        assert!(chat.persistent_session.is_none() && chat.active_pid.is_none());
        assert!(of_bot.persistent_session.is_some() && of_bot.active_pid.is_some());
        assert!(!of_bot.running_background_tasks.is_empty());
        crate::subprocess_cleanup::kill_processes_with_descendants(
            &[agent.id().unwrap() as i32],
            0,
        );
        assert!(gone(&mut agent, command).await);
    }
}
