//! Everything a run remembers. Only [`apply`](super::apply) changes it.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::format::Definition;
use crate::model::TaskStage;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunState {
    pub position: Position,
    /// The branch's head, or `None` when it could not be read.
    pub commit: Option<String>,
    /// Counts every time a step begins, repeats included. Action ids start
    /// with it, which is what keeps them from repeating.
    pub visit: u32,
    /// Rounds used by each step with `max_rounds`.
    pub rounds: BTreeMap<String, u32>,
    /// Rounds a person granted beyond `max_rounds`.
    pub extra_rounds: BTreeMap<String, u32>,
    /// Steps begun again because the commit moved, since a person last
    /// answered.
    pub rechecks: u32,
    /// Each step's latest result.
    pub evidence: BTreeMap<String, Evidence>,
    /// Each gate's approval of a commit, latest last. One that is stale stays,
    /// to send the run back to its gate.
    pub approvals: Vec<Approval>,
    /// What last went wrong, until a person answers.
    pub problem: Option<Problem>,
    /// Every action id issued, to tell a late result from an unknown one.
    pub issued: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum Position {
    NotStarted,
    /// Waiting for a plugin to name the step's agents.
    Choosing {
        step: String,
        action: String,
    },
    /// Waiting for every one of `work` to settle.
    Working {
        step: String,
        work: Vec<Work>,
    },
    /// Waiting for a person at a gate.
    Gate {
        step: String,
        action: String,
    },
    /// Waiting for a person at the built-in gate, about `step`.
    AskOwner {
        step: String,
        action: String,
    },
    Ended {
        step: String,
    },
    /// A person ended the run early, at `step` if it had started.
    Stopped {
        step: Option<String>,
    },
}

/// One agent, command or scm action of the current step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Work {
    /// `None` for a command or scm step.
    pub agent: Option<String>,
    /// The latest attempt's action.
    pub action: String,
    /// 1 for the first try.
    pub attempt: u32,
    pub status: WorkStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WorkStatus {
    Running,
    Finished {
        outcome: String,
        commit: Option<String>,
    },
    /// Out of retries.
    Failed {
        reason: String,
    },
}

/// A step's result and the commit it is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    pub outcome: String,
    pub commit: Option<String>,
    pub visit: u32,
    /// Each agent's own outcome. Empty for a command or scm step.
    pub agents: BTreeMap<String, String>,
    /// The commit moved, or a step that writes began, after this result. It
    /// stays stale even if the branch returns to the same commit.
    pub stale: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub gate: String,
    pub commit: Option<String>,
    /// What first made it stale, if anything did.
    pub stale: Option<Stale>,
}

/// Why an approval no longer stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stale {
    /// The commit moved, and not because a step was writing.
    Moved,
    /// The workflow went on to a step that writes.
    Rewritten,
}

/// Why the run needs a person, or left its normal path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub step: String,
    #[serde(flatten)]
    pub why: Why,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Why {
    /// These agents gave no result, with each one's reason.
    AgentsFailed {
        agents: BTreeMap<String, String>,
    },
    /// A command or scm action gave no result.
    ActionFailed {
        reason: String,
    },
    /// No usable choice of agents.
    ChoiceFailed {
        reason: String,
    },
    /// The definition has no target for this outcome.
    UnhandledOutcome {
        outcome: String,
    },
    /// The definition sends this outcome to the owner.
    Asked {
        outcome: String,
    },
    RoundsExhausted {
        rounds: u32,
    },
    /// The commit kept moving while the step ran.
    CommitKeptMoving,
}

fn holds(stale: bool, about: &Option<String>, now: &Option<String>) -> bool {
    !stale && about.is_some() && about == now
}

impl RunState {
    /// A run that has not started, on a branch whose head is `commit`.
    pub fn new(commit: Option<String>) -> Self {
        Self {
            position: Position::NotStarted,
            commit,
            visit: 0,
            rounds: BTreeMap::new(),
            extra_rounds: BTreeMap::new(),
            rechecks: 0,
            evidence: BTreeMap::new(),
            approvals: Vec::new(),
            problem: None,
            issued: BTreeSet::new(),
        }
    }

    /// The current step: the one being asked about at the built-in gate.
    pub fn step(&self) -> Option<&str> {
        match &self.position {
            Position::NotStarted => None,
            Position::Choosing { step, .. }
            | Position::Working { step, .. }
            | Position::Gate { step, .. }
            | Position::AskOwner { step, .. }
            | Position::Ended { step } => Some(step),
            Position::Stopped { step } => step.as_deref(),
        }
    }

    pub fn stage(&self, definition: &Definition) -> Option<TaskStage> {
        Some(definition.steps.get(self.step()?)?.stage())
    }

    pub fn is_over(&self) -> bool {
        matches!(
            self.position,
            Position::Ended { .. } | Position::Stopped { .. }
        )
    }

    /// `step`'s latest result, if it is about the current commit.
    pub fn current_evidence(&self, step: &str) -> Option<&Evidence> {
        self.evidence
            .get(step)
            .filter(|e| holds(e.stale, &e.commit, &self.commit))
    }

    /// The latest approval, if it is for the current commit.
    pub fn current_approval(&self) -> Option<&Approval> {
        self.approvals.last().filter(|a| self.stands(a))
    }

    pub(super) fn stands(&self, approval: &Approval) -> bool {
        holds(approval.stale.is_some(), &approval.commit, &self.commit)
    }
}
