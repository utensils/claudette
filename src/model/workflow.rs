//! A workflow run as it is stored. `workflow::store` has the rules.

use serde::{Deserialize, Serialize};

/// Where a run is, for lists. Written from the run's state, never read back
/// into it. A run is over when [`WorkflowRun::ended_at`] is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowRunStatus {
    /// Created, but not started.
    Pending,
    Running,
    /// Waiting for a person's answer.
    NeedsOwner,
    Done,
    /// A person stopped it, or a chat it needs was deleted.
    Stopped,
    /// What is stored about the run could not be used, so it cannot go on.
    Failed,
}

impl WorkflowRunStatus {
    pub const ALL: [Self; 6] = [
        Self::Pending,
        Self::Running,
        Self::NeedsOwner,
        Self::Done,
        Self::Stopped,
        Self::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::NeedsOwner => "needs_owner",
            Self::Done => "done",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == value)
    }
}

/// One try of one agent. It is over when
/// [`WorkflowRunAgent::finished_at`] is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowAgentStatus {
    /// Asked for; no chat session yet.
    Pending,
    /// Has a chat session.
    Running,
    /// Gave a result.
    Finished,
    /// Gave none.
    Failed,
    /// The run moved on or ended first.
    Cancelled,
}

impl WorkflowAgentStatus {
    pub const ALL: [Self; 5] = [
        Self::Pending,
        Self::Running,
        Self::Finished,
        Self::Failed,
        Self::Cancelled,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == value)
    }
}

/// What started a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowOriginKind {
    ChatSession,
}

impl WorkflowOriginKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChatSession => "chat_session",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        (value == Self::ChatSession.as_str()).then_some(Self::ChatSession)
    }
}

/// A run without its definition and state, which `workflow::store::load`
/// reads and checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkflowRun {
    pub id: String,
    pub workspace_id: String,
    pub origin_kind: WorkflowOriginKind,
    /// `None` once the chat is deleted.
    pub origin_session_id: Option<String>,
    pub origin_message_id: Option<String>,
    /// The message that started the run, and the text quoted in it.
    pub message: Option<String>,
    pub quote: Option<String>,
    pub status: WorkflowRunStatus,
    /// What the run waits for before it can go on, such as the workspace.
    pub waiting_for: Option<String>,
    /// Why the run ended, when the workflow itself did not end it: a
    /// `StoreError` code, `session_deleted` or `agent_session_deleted`.
    pub end_reason: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub ended_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkflowRunAgent {
    pub run_id: String,
    /// The action that runs this try.
    pub action_id: String,
    pub step: String,
    pub visit: u32,
    /// 1 the first time the step's agents ran, then 2, and so on. The engine's
    /// own `rounds` counts only steps with a limit.
    pub round: u32,
    /// 1 for the first try, so `attempt - 1` is the number of retries.
    pub attempt: u32,
    pub bot: String,
    /// The bot as it was when the run was created.
    pub bot_config: serde_json::Value,
    pub chat_session_id: Option<String>,
    /// The commit it was asked about.
    pub commit: Option<String>,
    /// The commit it finished on. When it differs, the engine may have thrown
    /// the result away and asked again.
    pub result_commit: Option<String>,
    pub status: WorkflowAgentStatus,
    pub deadline: Option<String>,
    pub outcome: Option<String>,
    pub report: Option<serde_json::Value>,
    pub error: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// What the owner answered to one question of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerAnswer {
    /// The question's action.
    pub action_id: String,
    /// The gate, or the step the run asked about.
    pub step: String,
    pub answer: String,
    pub comment: Option<String>,
    pub answered_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workflow_statuses_round_trip_as_text() {
        for s in WorkflowRunStatus::ALL {
            assert_eq!(WorkflowRunStatus::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        for s in WorkflowAgentStatus::ALL {
            assert_eq!(WorkflowAgentStatus::parse(s.as_str()), Some(s));
            assert_eq!(serde_json::to_value(s).unwrap(), s.as_str());
        }
        assert_eq!(WorkflowRunStatus::parse("later"), None);
        assert_eq!(WorkflowAgentStatus::parse("later"), None);
        assert_eq!(WorkflowOriginKind::parse("later"), None);
    }
}
