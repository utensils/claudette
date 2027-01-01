//! An [`AgentHost`] for tests: a real SQLite file for the sessions, and a
//! call log instead of agents.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::db::Database;
use crate::slash_commands::SlashCommand;

use super::{
    AgentHost, BackendCheck, PromptReply, SendSpec, SessionLiveness, SessionLocks,
    SessionPendingPrompt,
};

/// One thing the caller asked the host to do. A send is logged when it
/// starts, before [`FakeAgentHost::send_delay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Call {
    CreateSession {
        workspace_id: String,
        name: String,
    },
    Send {
        session: String,
        prompt: String,
        spec: SendSpec,
    },
    Steer {
        session: String,
        prompt: String,
    },
    Stop {
        session: String,
    },
    StopBackground {
        session: String,
    },
    Archive {
        session: String,
    },
    Respond {
        session: String,
        request_id: String,
        reply: PromptReply,
    },
}

/// An operation a test can make fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Op {
    CreateSession,
    Send,
    StopBackground,
}

/// Sessions are rows of the database at `db_path`; everything else is
/// memory a test sets and reads.
#[derive(Default)]
pub(crate) struct FakeAgentHost {
    db_path: PathBuf,
    locks: SessionLocks,
    pub calls: Mutex<Vec<Call>>,
    /// Sessions with a live agent entry.
    pub live: Mutex<HashMap<String, SessionLiveness>>,
    /// Pending interactive prompts per session.
    pub pending: Mutex<HashMap<String, Vec<SessionPendingPrompt>>>,
    pub fail: Mutex<HashSet<Op>>,
    /// How long a send takes before the turn is running.
    pub send_delay: Mutex<Duration>,
    /// A send waits for this before the turn is running, so whoever holds it
    /// says when that is.
    pub send_gate: tokio::sync::Mutex<()>,
    /// What [`AgentHost::check_agent`] finds, by backend id (`""` for none
    /// named); any other backend is usable.
    pub backends: Mutex<HashMap<String, BackendCheck>>,
    pub skills: Mutex<Vec<SlashCommand>>,
    /// Command files: name (without its `/`) to text.
    pub command_files: Mutex<HashMap<String, String>>,
    /// What every worktree's branch stands at.
    pub shas: Mutex<(Option<String>, Option<String>)>,
    /// Ask git instead of `shas`.
    pub real_shas: std::sync::atomic::AtomicBool,
}

impl FakeAgentHost {
    pub fn new(db_path: &Path) -> Arc<Self> {
        Arc::new(Self {
            db_path: db_path.to_path_buf(),
            ..Default::default()
        })
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    pub fn set_live(&self, session: &str, live: SessionLiveness) {
        self.live.lock().unwrap().insert(session.to_string(), live);
    }

    /// The session's turn ended: it stays live and is idle.
    pub fn set_idle(&self, session: &str) {
        self.set_live(session, SessionLiveness::default());
    }

    /// The session's agent raised `prompt` and waits for the reply.
    pub fn ask(&self, session: &str, prompt: SessionPendingPrompt) {
        self.pending
            .lock()
            .unwrap()
            .entry(session.to_string())
            .or_default()
            .push(prompt);
        self.live
            .lock()
            .unwrap()
            .entry(session.to_string())
            .or_default()
            .needs_attention = true;
    }

    fn log(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }

    fn fails(&self, op: Op) -> bool {
        self.fail.lock().unwrap().contains(&op)
    }
}

#[async_trait::async_trait]
impl AgentHost for FakeAgentHost {
    fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn session_locks(&self) -> &SessionLocks {
        &self.locks
    }

    async fn create_session(&self, workspace_id: &str, name: &str) -> Result<String, String> {
        self.log(Call::CreateSession {
            workspace_id: workspace_id.into(),
            name: name.into(),
        });
        if self.fails(Op::CreateSession) {
            return Err("no sessions today".into());
        }
        let db = Database::open(&self.db_path).map_err(|e| e.to_string())?;
        let session = db
            .create_chat_session(workspace_id)
            .map_err(|e| e.to_string())?;
        db.rename_chat_session(&session.id, name)
            .map_err(|e| e.to_string())?;
        Ok(session.id)
    }

    async fn send_prompt(
        &self,
        chat_session_id: &str,
        prompt: &str,
        spec: &SendSpec,
    ) -> Result<(), String> {
        self.log(Call::Send {
            session: chat_session_id.into(),
            prompt: prompt.into(),
            spec: spec.clone(),
        });
        let delay = *self.send_delay.lock().unwrap();
        tokio::time::sleep(delay).await;
        drop(self.send_gate.lock().await);
        if self.fails(Op::Send) {
            return Err("backend unreachable".into());
        }
        // As in the app, which looks at the workspace just before it saves.
        let db = Database::open(&self.db_path).map_err(|e| e.to_string())?;
        if let Ok(Some(chat)) = db.get_chat_session(chat_session_id) {
            let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
            let of_chat = workspaces.iter().find(|w| w.id == chat.workspace_id);
            let sleeping = of_chat.is_some_and(|w| w.sleeping);
            if crate::ops::workspace_sleep::send_wakes(sleeping, spec.never_wakes)? {
                db.set_workspace_sleeping(&chat.workspace_id, false)
                    .map_err(|e| e.to_string())?;
            }
        }
        // The turn is running now.
        self.set_live(
            chat_session_id,
            SessionLiveness {
                busy: true,
                ..Default::default()
            },
        );
        Ok(())
    }

    async fn steer_prompt(&self, chat_session_id: &str, prompt: &str) -> Result<(), String> {
        if !self
            .session(chat_session_id)
            .await
            .is_some_and(|s| s.steerable)
        {
            return Err("no running turn to steer".into());
        }
        self.log(Call::Steer {
            session: chat_session_id.into(),
            prompt: prompt.into(),
        });
        Ok(())
    }

    async fn stop_agent(&self, chat_session_id: &str) -> Result<(), String> {
        self.log(Call::Stop {
            session: chat_session_id.into(),
        });
        // As the app's Stop does: a drained prompt can no longer be answered.
        self.pending.lock().unwrap().remove(chat_session_id);
        // It ends the turn and nothing else.
        if let Some(live) = self.live.lock().unwrap().get_mut(chat_session_id) {
            *live = SessionLiveness {
                background: live.background,
                remote_control: live.remote_control,
                ..Default::default()
            };
        }
        Ok(())
    }

    async fn stop_background(&self, chat_session_id: &str) -> Result<(), String> {
        self.log(Call::StopBackground {
            session: chat_session_id.into(),
        });
        if self.fails(Op::StopBackground) {
            return Err("it does not end".into());
        }
        if let Some(live) = self.live.lock().unwrap().get_mut(chat_session_id)
            && !live.busy
        {
            live.background = false;
        }
        Ok(())
    }

    async fn archive_session(&self, chat_session_id: &str) -> Result<(), String> {
        self.log(Call::Archive {
            session: chat_session_id.into(),
        });
        // As in the app, the agent entry goes with its prompts, then the row
        // is archived.
        self.live.lock().unwrap().remove(chat_session_id);
        self.pending.lock().unwrap().remove(chat_session_id);
        Database::open(&self.db_path)
            .and_then(|db| db.archive_chat_session_only(chat_session_id))
            .map_err(|e| e.to_string())
    }

    async fn live_sessions(&self) -> HashMap<String, SessionLiveness> {
        self.live.lock().unwrap().clone()
    }

    async fn pending_requests(&self, chat_session_id: &str) -> Vec<SessionPendingPrompt> {
        self.pending
            .lock()
            .unwrap()
            .get(chat_session_id)
            .cloned()
            .unwrap_or_default()
    }

    async fn respond_to_request(
        &self,
        chat_session_id: &str,
        request_id: &str,
        reply: PromptReply,
    ) -> Result<usize, String> {
        let remaining = {
            let mut pending = self.pending.lock().unwrap();
            let list = pending.entry(chat_session_id.to_string()).or_default();
            let at = list
                .iter()
                .position(|p| p.request_id == request_id)
                .ok_or_else(|| format!("no pending request {request_id}"))?;
            list.remove(at);
            list.len()
        };
        if remaining == 0
            && let Some(live) = self.live.lock().unwrap().get_mut(chat_session_id)
        {
            live.needs_attention = false;
        }
        self.log(Call::Respond {
            session: chat_session_id.into(),
            request_id: request_id.into(),
            reply,
        });
        Ok(remaining)
    }

    async fn check_agent(&self, backend_id: Option<&str>, _model: Option<&str>) -> BackendCheck {
        self.backends
            .lock()
            .unwrap()
            .get(backend_id.unwrap_or_default())
            .cloned()
            .unwrap_or(BackendCheck::Usable)
    }

    fn skills(&self, _repo_path: &Path) -> Vec<SlashCommand> {
        self.skills.lock().unwrap().clone()
    }

    fn command_text(&self, _repo_path: &Path, name: &str) -> Option<String> {
        self.command_files
            .lock()
            .unwrap()
            .get(name.trim_start_matches('/'))
            .cloned()
    }

    async fn branch_shas(
        &self,
        worktree: &str,
        base_branch: &str,
    ) -> (Option<String>, Option<String>) {
        if self.real_shas.load(std::sync::atomic::Ordering::SeqCst) {
            return super::branch_shas(worktree, base_branch).await;
        }
        self.shas.lock().unwrap().clone()
    }
}
