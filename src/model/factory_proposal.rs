//! A factory an agent proposed in an ordinary chat (`propose_factory`), and
//! what the owner did with it. Agents propose, people start: a proposal is
//! only a card until the owner sets up a factory from it.

use serde::{Deserialize, Serialize};

use super::factory::TaskRisk;

/// One draft task of a proposal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProposedTask {
    pub title: String,
    pub spec: String,
    pub acceptance: Vec<String>,
    pub risk: Option<TaskRisk>,
    /// Positions of other tasks in the same proposal (0-based).
    pub depends_on: Vec<usize>,
    pub hot_files: Vec<String>,
}

/// What the agent proposed. No budget and no permissions: those are the
/// owner's, set on the setup sheet or in the CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProposalPayload {
    pub goal: String,
    pub name: Option<String>,
    pub tasks: Vec<ProposedTask>,
    /// Why the work splits well, in one or two sentences.
    pub reason: String,
    /// A suggestion only; the owner picks the worker limit.
    pub max_workers: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProposalStatus {
    Open,
    Accepted,
    Dismissed,
}

impl ProposalStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Accepted => "accepted",
            Self::Dismissed => "dismissed",
        }
    }

    /// Unknown text (a newer build sharing the database) reads as
    /// `dismissed`, which offers no action.
    pub fn parse(text: &str) -> Self {
        match text {
            "open" => Self::Open,
            "accepted" => Self::Accepted,
            _ => Self::Dismissed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryProposal {
    pub id: String,
    pub chat_session_id: String,
    pub workspace_id: String,
    pub repository_id: String,
    pub payload: ProposalPayload,
    pub status: ProposalStatus,
    /// The factory set up from it, once accepted.
    pub factory_id: Option<String>,
    pub created_at: String,
    pub resolved_at: Option<String>,
}
