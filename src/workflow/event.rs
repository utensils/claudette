//! What happens to a run, and what a run asks an executor to do.

use serde::{Deserialize, Serialize};

use super::format::{Access, Report};
use super::state::Problem;

/// See [`Event::ChooseAgain`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LateAnswer {
    pub action: String,
    pub outcome: String,
}

/// Something that happened, reported by the executor.
///
/// Results name the [`Action::id`] they answer, so one that is late or sent
/// twice can never be taken for the answer to a newer action. Commits are
/// `None` when the branch's head could not be read. That does not mean it stayed
/// where it was: an unknown commit never matches another, so every earlier
/// result, approval and other answer about a commit stops counting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Start,
    /// The branch's head moved, or could be read again, and no result has
    /// reported it.
    CommitChanged {
        commit: Option<String>,
    },
    /// The branch's head moved, and the agents a plugin chose for the old one
    /// have no part in that: none has begun, or they only read. Their step
    /// begins again with a new choice, also when it writes, where
    /// [`Event::CommitChanged`] would take the commit for the step's own. The
    /// same as that event for any other step.
    ///
    /// `answer` is set when an agent's result brought the news. It is kept as
    /// the result about an earlier commit that it is, and counts for nothing.
    ChooseAgain {
        commit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<LateAnswer>,
    },
    /// The plugin's answer to [`ActionKind::ChooseAgents`]. Checked here: an
    /// empty or repeated list, or several agents for a step that writes,
    /// stops the step.
    AgentsChosen {
        action: String,
        agents: Vec<String>,
        reason: String,
    },
    /// An agent, command or scm action finished with a result. `commit` is
    /// the head it finished on.
    Finished {
        action: String,
        outcome: String,
        commit: Option<String>,
    },
    /// An action ended with no result: a crash, a time limit, an invalid
    /// report, a command that could not start. It names no commit: if the
    /// action moved the branch's head, send [`Event::CommitChanged`] first.
    Failed {
        action: String,
        reason: String,
    },
    /// The agent of a step that writes gave its report, and Claudette could not
    /// commit its changes. No retry, and [`FailurePolicy`] has no say: another
    /// agent would not help, so the owner is asked.
    ///
    /// [`FailurePolicy`]: super::format::FailurePolicy
    CommitFailed {
        action: String,
        reason: String,
    },
    /// A person's answer to [`ActionKind::AskOwner`].
    Answered {
        action: String,
        answer: String,
    },
    /// A person stopped the run.
    Stop,
    /// A kind of event this version does not know. Always ignored.
    #[serde(other)]
    Unknown,
}

/// Something for the executor to do once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    /// Never reused within a run, and the same whenever the same events are
    /// replayed. Unique only together with the run's own id.
    pub id: String,
    pub step: String,
    /// The commit to work on or decide about.
    pub commit: Option<String>,
    #[serde(flatten)]
    pub kind: ActionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionKind {
    RunAgent {
        agent: String,
        access: Access,
        report: Report,
        /// Continue this step's session instead of starting one.
        session: Option<String>,
    },
    /// Ask `choose`'s plugin which agents to run.
    ChooseAgents {
        choose: String,
    },
    RunCommand {
        run: Vec<String>,
    },
    RunScm {
        action: String,
    },
    AskOwner {
        answers: Vec<String>,
        /// Steps whose result on this commit is missing. While there are
        /// any, `approve` runs them again rather than approving.
        missing: Vec<String>,
        /// Why the run came here, when something went wrong on the way.
        problem: Option<Problem>,
    },
    /// Stop an earlier action, or withdraw a question. Its result, if one
    /// still arrives, is ignored.
    Cancel {
        target: String,
    },
}

/// Why an event changed nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Ignored {
    NotStarted,
    AlreadyStarted,
    /// The run ended or was stopped.
    RunOver,
    /// This action's result is already in.
    Duplicate {
        action: String,
    },
    /// The run has moved on from this action, or replaced it.
    Late {
        action: String,
    },
    /// The run never issued this action.
    UnknownAction {
        action: String,
    },
    /// The open action cannot have this result.
    UnknownOutcome {
        action: String,
        outcome: String,
    },
    /// The wrong kind of event for this action: an answer to an agent, say.
    WrongEvent {
        action: String,
    },
    SameCommit,
    UnknownEvent,
    /// The state names a step the definition lacks: it belongs to another
    /// definition.
    NoSuchStep {
        step: String,
    },
}

impl std::fmt::Display for Ignored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotStarted => write!(f, "the run has not started"),
            Self::AlreadyStarted => write!(f, "the run has already started"),
            Self::RunOver => write!(f, "the run is over"),
            Self::Duplicate { action } => write!(f, "`{action}` already has a result"),
            Self::Late { action } => write!(f, "the run has moved on from `{action}`"),
            Self::UnknownAction { action } => write!(f, "the run never issued `{action}`"),
            Self::UnknownOutcome { action, outcome } => {
                write!(f, "`{action}` cannot have the result `{outcome}`")
            }
            Self::WrongEvent { action } => write!(f, "wrong kind of event for `{action}`"),
            Self::SameCommit => write!(f, "the run is already at this commit"),
            Self::UnknownEvent => write!(f, "unknown kind of event"),
            Self::NoSuchStep { step } => write!(f, "the definition has no step `{step}`"),
        }
    }
}
