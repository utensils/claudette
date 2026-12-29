//! What a caller tells an agent session, and what it learns about one.

use std::collections::HashMap;

use serde_json::Value;

/// How a prompt is sent into a session. `permission` is not optional:
/// `send_chat_message` treats a missing level as `full`, so every send here
/// names its level, a reviewer's above all.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SendSpec {
    pub permission: String,
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Suppress clean `Finished` completion notifications (still alerts on
    /// `Error`). For autonomous turns nobody is waiting on, such as waking a
    /// factory's lead.
    #[serde(default)]
    pub quiet_completion: bool,
    /// Plan-mode override for this turn (`Some(true)` keeps/enters plan mode,
    /// `Some(false)` / `None` runs normally).
    pub plan_mode: Option<bool>,
    /// Refuse the send when the workspace is asleep, instead of waking it: only
    /// the owner's call of a bot wakes one, and not what the bot is sent.
    #[serde(default)]
    pub never_wakes: bool,
}

/// What the host knows about a session with a live agent entry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionLiveness {
    /// A turn is in flight.
    pub busy: bool,
    /// The session waits on a question, plan or approval.
    pub needs_attention: bool,
    /// Background tasks the agent started are still running, or their
    /// completion turn is about to be injected: the agent is not done.
    pub background: bool,
    /// A turn is in flight in a persistent session whose harness can steer
    /// it, so a message can be steered into it (a nudge).
    pub steerable: bool,
    /// Claude Remote Control is on: a turn may begin at any time, from outside
    /// Claudette. Says nothing about a turn being in flight.
    pub remote_control: bool,
}

impl SessionLiveness {
    /// Whether a new prompt may be sent now. A session waiting on a person
    /// is not idle (a new send would deny the pending prompt), and neither
    /// is one with background tasks (their completion turn is still to come).
    pub fn idle(self) -> bool {
        !self.busy && !self.needs_attention && !self.background
    }

    /// Whether the session may be woken with a message now. Background
    /// tasks do not hold a wake back: a watcher may never end.
    pub fn accepts_wake(self) -> bool {
        !self.busy && !self.needs_attention
    }

    /// The liveness of one agent entry in `AppState.agents`.
    pub fn of(agent: LivenessInput) -> Self {
        Self {
            busy: agent.active_pid.is_some(),
            needs_attention: agent.needs_attention,
            background: agent.running_background_tasks > 0 || agent.background_wake_active,
            steerable: agent.active_pid.is_some() && agent.steer_capable,
            remote_control: agent.remote_control,
        }
    }
}

/// The fields of an `AgentSessionState` that decide [`SessionLiveness`],
/// named so the mapping is checked by name, not position.
#[derive(Debug, Clone, Copy, Default)]
pub struct LivenessInput {
    pub active_pid: Option<u32>,
    pub needs_attention: bool,
    pub running_background_tasks: usize,
    pub background_wake_active: bool,
    /// The session has a persistent agent process whose harness can steer
    /// a running turn (Claude Code, Codex app-server; not ACP).
    pub steer_capable: bool,
    pub remote_control: bool,
}

/// What [`AgentHost::check_agent`](super::AgentHost::check_agent) found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendCheck {
    Usable,
    /// A definite cause (D36): not configured, disabled, unknown model, no
    /// API key. A fallback may stand in.
    Unavailable(String),
    /// Anything else (model discovery, the database): the run fails with
    /// this error and its model is never switched silently.
    Error(String),
}

/// One pending interactive prompt held on a live chat session.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionPendingPrompt {
    pub request_id: String,
    pub tool_name: String,
    pub input: Value,
}

/// The reply to a [`SessionPendingPrompt`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptReply {
    Answer {
        answers: HashMap<String, String>,
    },
    Approval {
        approved: bool,
        reason: Option<String>,
    },
}
