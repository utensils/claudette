//! Why a definition is refused.

use serde::Serialize;

use super::format::{ASK_OWNER, FORMAT_VERSION};
use super::text::TextProblem;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum DefinitionError {
    /// Not JSON, or a field is missing, misspelt or has a wrong value.
    Malformed {
        message: String,
    },
    /// `found` is the version as written, or `none`.
    UnknownVersion {
        found: String,
    },
    /// `found` is the type as written, or `none`.
    UnknownStepType {
        step: String,
        found: String,
    },
    /// No `start`, or it names no step.
    MissingStart {
        start: String,
    },
    /// `outcome` is a key of `on`, `exhausted`, or (for the step `defaults`)
    /// `failed`.
    UnknownTarget {
        step: String,
        outcome: String,
        target: String,
    },
    /// The step's type can never have this outcome.
    UnknownOutcome {
        step: String,
        outcome: String,
    },
    /// These steps can repeat with nobody asked and no limit.
    UnlimitedLoop {
        steps: Vec<String>,
    },
    /// No outcome of the step leads to an `end`. Asking the owner because
    /// something failed does not count.
    NoWayToEnd {
        step: String,
    },
    WriteStepWithSeveralAgents {
        step: String,
        agents: Vec<String>,
    },
    /// Neither `use` nor `choose`, or a blank name.
    NoAgents {
        step: String,
    },
    DuplicateAgent {
        step: String,
        agent: String,
    },
    UseAndChoose {
        step: String,
    },
    /// `choose` is not `lua:<plugin>`.
    BadChoose {
        step: String,
        choose: String,
    },
    /// `combine: findings` on a step whose report is something else.
    CombineWithoutFindings {
        step: String,
    },
    /// `session` names no agents step.
    UnknownSession {
        step: String,
        session: String,
    },
    /// `exhausted` without `max_rounds` would never apply.
    ExhaustedWithoutLimit {
        step: String,
    },
    LimitOutOfRange {
        step: String,
        field: String,
        value: u32,
        min: u32,
        max: u32,
    },
    /// A `title` or `description` that is not one line of plain text of at most
    /// `max` characters. No `step`: the workflow's own.
    BadText {
        #[serde(skip_serializing_if = "Option::is_none")]
        step: Option<String>,
        field: String,
        problem: TextProblem,
        max: usize,
    },
    /// A command step without a program, or an scm step without an action.
    NothingToRun {
        step: String,
    },
    /// The gate approves a commit but has no `approve` outcome, so nothing
    /// would tie its answers to the checks and reviews.
    NoApproveOutcome {
        step: String,
    },
    /// The step needs approval, but the run can get to it from `start` without
    /// passing a gate about a commit.
    NeedsApprovalBeforeGate {
        step: String,
    },
    /// `requires` names a step that needs approval. The gate would have to run
    /// it to get its result, before anyone approved.
    RequirementNeedsApproval {
        step: String,
        requires: String,
    },
    /// `requires` names no command or `findings` step.
    UnknownRequirement {
        step: String,
        requires: String,
    },
    /// `requires` names a step that cannot run on the way to the gate.
    RequirementNotBefore {
        step: String,
        requires: String,
    },
    /// Whatever the run does, a step that writes makes `requires`'s result
    /// stale before the gate, so it could never approve. When the gate has no
    /// `requires`, this is one of the steps it needs by default.
    RequirementAlwaysStale {
        step: String,
        requires: String,
    },
    /// A step that needs approval and follows it at `gate` only after a step
    /// that writes, which makes the approval stale, so it could never run.
    ApprovalAlwaysStale {
        step: String,
        gate: String,
    },
    /// Every way to an `end` needs an approval that no answer gives with nothing
    /// written since, so the run would go back to a gate forever.
    NeverFinishes,
    /// `requires: []` would approve without evidence.
    EmptyRequires {
        step: String,
    },
    /// A step has the name of the built-in gate.
    ReservedName {
        step: String,
    },
}

impl std::fmt::Display for DefinitionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed { message } => write!(f, "invalid workflow: {message}"),
            Self::UnknownVersion { found } => write!(
                f,
                "unknown workflow version {found}; this app reads version {FORMAT_VERSION}"
            ),
            Self::UnknownStepType { step, found } => {
                write!(f, "step `{step}` has unknown type {found}")
            }
            Self::MissingStart { start } if start.is_empty() => {
                write!(f, "the workflow has no `start`")
            }
            Self::MissingStart { start } => write!(f, "`start` names no step: `{start}`"),
            Self::UnknownTarget {
                step,
                outcome,
                target,
            } => write!(f, "`{step}`: `{outcome}` leads to unknown step `{target}`"),
            Self::UnknownOutcome { step, outcome } => {
                write!(f, "step `{step}` can never have the outcome `{outcome}`")
            }
            Self::UnlimitedLoop { steps } => write!(
                f,
                "steps `{}` can repeat forever; give one of them `max_rounds`, or put a gate \
                 between them",
                steps.join("`, `")
            ),
            Self::NoWayToEnd { step } => write!(f, "step `{step}` cannot reach an `end` step"),
            Self::WriteStepWithSeveralAgents { step, agents } => write!(
                f,
                "step `{step}` writes, so it can use only one agent, not {}",
                agents.len()
            ),
            Self::NoAgents { step } => write!(f, "step `{step}` names no agent"),
            Self::DuplicateAgent { step, agent } => {
                write!(f, "step `{step}` uses `{agent}` more than once")
            }
            Self::UseAndChoose { step } => {
                write!(f, "step `{step}` has both `use` and `choose`; keep one")
            }
            Self::BadChoose { step, choose } => write!(
                f,
                "step `{step}`: `choose` must be `lua:<plugin>`, not `{choose}`"
            ),
            Self::CombineWithoutFindings { step } => write!(
                f,
                "step `{step}` combines findings but its report is not `findings`"
            ),
            Self::UnknownSession { step, session } => write!(
                f,
                "step `{step}` continues the session of `{session}`, which is not an agents step"
            ),
            Self::ExhaustedWithoutLimit { step } => {
                write!(f, "step `{step}` has `exhausted` but no `max_rounds`")
            }
            Self::LimitOutOfRange {
                step,
                field,
                value,
                min,
                max,
            } => write!(
                f,
                "`{step}`: `{field}` must be from {min} to {max}, not {value}"
            ),
            Self::BadText {
                step,
                field,
                problem,
                max,
            } => {
                match step {
                    Some(step) => write!(f, "`{step}`: `{field}` ")?,
                    None => write!(f, "the workflow's `{field}` ")?,
                }
                match problem {
                    TextProblem::Blank => write!(f, "is empty; leave it out instead"),
                    TextProblem::TooLong => write!(f, "is longer than {max} characters"),
                    TextProblem::NotPlain => write!(
                        f,
                        "must be one line of plain text, without control or invisible \
                         characters or ones that change the text's direction"
                    ),
                }
            }
            Self::NothingToRun { step } => write!(f, "step `{step}` has nothing to run"),
            Self::NoApproveOutcome { step } => {
                write!(f, "gate `{step}` needs an `approve` outcome")
            }
            Self::NeedsApprovalBeforeGate { step } => write!(
                f,
                "step `{step}` needs approval, but the run can reach it without passing an \
                 approval gate; put a gate before it, or set `needs_approval` to false if it \
                 may run on code nobody approved"
            ),
            Self::RequirementNeedsApproval { step, requires } => write!(
                f,
                "gate `{step}` requires `{requires}`, which itself needs approval; set its \
                 `needs_approval` to false if it may run before the gate"
            ),
            Self::UnknownRequirement { step, requires } => write!(
                f,
                "gate `{step}` requires `{requires}`, which is not a command or findings step"
            ),
            Self::RequirementNotBefore { step, requires } => write!(
                f,
                "gate `{step}` requires `{requires}`, which cannot run before it"
            ),
            Self::RequirementAlwaysStale { step, requires } => write!(
                f,
                "gate `{step}` needs the result of `{requires}`, but a step that writes always \
                 comes after it; run `{requires}` last, or name other steps in `requires`"
            ),
            Self::ApprovalAlwaysStale { step, gate } => write!(
                f,
                "`{step}` needs the approval from `{gate}`, but a step that writes always comes \
                 between; add an approval gate after that step"
            ),
            Self::NeverFinishes => write!(
                f,
                "the workflow can never finish: every way to an `end` needs an approval, but a \
                 step that writes always comes after the answer; let an answer lead there directly"
            ),
            Self::EmptyRequires { step } => write!(
                f,
                "gate `{step}` has an empty `requires`; name the steps or leave it out"
            ),
            Self::ReservedName { step } => {
                write!(f, "`{step}` is built in ({ASK_OWNER}); rename the step")
            }
        }
    }
}

impl std::error::Error for DefinitionError {}
