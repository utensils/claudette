//! The live agents of the app, by chat session id.
//!
//! A bot that edits files begins as soon as every agent of its workspace is
//! idle. Many places end a turn, a background task, Remote Control or a whole
//! session, and each does it by writing to this map. So the map itself says
//! when a session does something else than before, and none of those places has
//! to remember it.

use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::time::Instant;

use claudette::agent_host::{LivenessInput, SessionLiveness};
use tokio::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard, TryLockError};

use crate::commands::review_workspace::REVIEWS;
use crate::state::{AgentSessionState, ClaudeRemoteControlLifecycle};

type Sessions = HashMap<String, AgentSessionState>;

/// Called with a workspace's id.
type Told = Box<dyn Fn(&str) + Send + Sync>;

pub struct Agents {
    sessions: RwLock<Sessions>,
    changed: Told,
}

impl Agents {
    /// `changed` is called while the map is locked, so it must not read it.
    pub fn new(changed: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            sessions: RwLock::default(),
            changed: Box::new(changed),
        }
    }

    pub async fn read(&self) -> RwLockReadGuard<'_, Sessions> {
        self.sessions.read().await
    }

    pub fn try_read(&self) -> Result<RwLockReadGuard<'_, Sessions>, TryLockError> {
        self.sessions.try_read()
    }

    pub async fn write(&self) -> AgentsMut<'_> {
        let sessions = self.sessions.write().await;
        AgentsMut {
            before: working(&sessions),
            sessions,
            changed: &self.changed,
        }
    }
}

/// Tells about every session that worked before and is gone, idle or does
/// something else when this is dropped.
pub struct AgentsMut<'a> {
    sessions: RwLockWriteGuard<'a, Sessions>,
    before: Vec<Working>,
    changed: &'a Told,
}

struct Working {
    session: String,
    workspace: String,
    liveness: SessionLiveness,
}

fn working(sessions: &Sessions) -> Vec<Working> {
    let live = sessions.iter().map(|(id, s)| (id, s, liveness(s)));
    let working = live.filter(|(_, _, l)| !l.idle() || l.remote_control);
    working
        .map(|(id, s, liveness)| Working {
            session: id.clone(),
            workspace: s.workspace_id.clone(),
            liveness,
        })
        .collect()
}

impl Deref for AgentsMut<'_> {
    type Target = Sessions;

    fn deref(&self) -> &Sessions {
        &self.sessions
    }
}

impl DerefMut for AgentsMut<'_> {
    fn deref_mut(&mut self) -> &mut Sessions {
        &mut self.sessions
    }
}

impl Drop for AgentsMut<'_> {
    fn drop(&mut self) {
        for before in &self.before {
            let now = self.sessions.get(&before.session).map(liveness);
            if now != Some(before.liveness) {
                (self.changed)(&before.workspace);
            }
        }
    }
}

/// What the session does now.
pub fn liveness(session: &AgentSessionState) -> SessionLiveness {
    SessionLiveness::of(LivenessInput {
        active_pid: session.active_pid,
        needs_attention: session.needs_attention,
        running_background_tasks: session.running_background_tasks.len(),
        background_wake_active: session.background_wake_active || session.teardown.is_running(),
        steer_capable: session
            .persistent_session
            .as_ref()
            .is_some_and(|p| p.capabilities().steer_turn),
        remote_control: matches!(
            session.claude_remote_control.state,
            ClaudeRemoteControlLifecycle::Enabling
                | ClaudeRemoteControlLifecycle::Ready
                | ClaudeRemoteControlLifecycle::Connected
                | ClaudeRemoteControlLifecycle::Reconnecting
        ),
    })
}

/// Whether an agent works in this session: in a turn, or as a child agent or
/// background task that outlived its turn.
pub(crate) fn session_is_busy(chat_session_id: &str, session: &AgentSessionState) -> bool {
    session.active_pid.is_some()
        || !session.running_background_tasks.is_empty()
        || session.background_wake_active
        || session.teardown.is_running()
        || REVIEWS.has_live_children(chat_session_id, Instant::now())
}

/// Whether a question, a plan or a tool request in this session still waits for
/// an answer. Looking at the chat clears only the first.
pub(crate) fn waits_for_owner(session: &AgentSessionState) -> bool {
    session.needs_attention || !session.pending_permissions.is_empty()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::commands::chat::lifecycle::tests::fresh_session;
    use crate::state::ClaudeRemoteControlStatus;

    /// Every event that can free a workspace's turn is told once, after it
    /// happened, and nothing else is.
    #[tokio::test]
    async fn whatever_ends_an_agents_work_is_told() {
        type Change = fn(&mut AgentSessionState);
        let ends: [(&str, Change, Change); 5] = [
            ("turn", |s| s.active_pid = Some(1), |s| s.active_pid = None),
            (
                "question",
                |s| s.needs_attention = true,
                |s| s.reset_attention(),
            ),
            (
                "background task",
                |s| {
                    s.running_background_tasks.insert("t".into());
                },
                |s| s.forget_background_tasks(),
            ),
            (
                "wake",
                |s| s.background_wake_active = true,
                |s| s.background_wake_active = false,
            ),
            (
                "remote control",
                |s| s.claude_remote_control.state = ClaudeRemoteControlLifecycle::Ready,
                |s| s.claude_remote_control = ClaudeRemoteControlStatus::disabled(),
            ),
        ];
        let told = Arc::new(Mutex::new(Vec::new()));
        let log = told.clone();
        let agents = Agents::new(move |w| log.lock().unwrap().push(w.to_string()));
        let session = fresh_session("sid", 1, None);
        let workspace = session.workspace_id.clone();
        agents.write().await.insert("chat".into(), session);
        let taken = || std::mem::take(&mut *told.lock().unwrap());
        for (what, begin, end) in ends {
            begin(agents.write().await.get_mut("chat").unwrap());
            agents.write().await.get_mut("chat").unwrap().turn_count += 1;
            assert!(taken().is_empty(), "{what}");
            end(agents.write().await.get_mut("chat").unwrap());
            assert_eq!(taken(), [workspace.as_str()], "{what}");
        }
        agents.write().await.get_mut("chat").unwrap().active_pid = Some(1);
        agents.write().await.remove("chat");
        assert_eq!(taken(), [workspace.as_str()], "removed");
    }
}
