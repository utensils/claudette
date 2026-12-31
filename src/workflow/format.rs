//! The workflow definition format, version 1.
//!
//! These types reject fields they do not know, so a misspelt `max_rounds` or
//! `access` is an error rather than a silent default. Read a definition
//! through [`Workflow`](super::Workflow), which names each problem and
//! refuses an invalid one.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::model::TaskStage;

pub const FORMAT_VERSION: u32 = 1;

/// The built-in gate a step that cannot continue goes to. A target anywhere,
/// never the name of a step.
pub const ASK_OWNER: &str = "ask_owner";
/// [`ASK_OWNER`]'s answers: run the step again, or end the run.
pub const RETRY: &str = "retry";
pub const STOP: &str = "stop";

/// The gate outcome that approves a commit. See [`GateStep::requires`].
pub const APPROVE: &str = "approve";

/// The prefix of an agents step's `choose`.
pub const LUA_PREFIX: &str = "lua:";

pub mod outcome {
    pub const CLEAN: &str = "clean";
    pub const BLOCKING: &str = "blocking";
    pub const COMPLETED: &str = "completed";
    pub const BLOCKED: &str = "blocked";
    pub const NEEDS_DECISION: &str = "needs_decision";
    pub const READY: &str = "ready";
    pub const ANSWERED: &str = "answered";
    pub const PASSED: &str = "passed";
    pub const FAILED: &str = "failed";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub version: u32,
    pub id: String,
    /// What people read instead of `id`. For this and every other text, see
    /// [`text`](super::text).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What the workflow is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The first step's name.
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub defaults: Defaults,
    #[serde(default)]
    pub steps: BTreeMap<String, Step>,
}

impl Definition {
    /// How many steps people are told it has: those that do something, so not
    /// the end steps.
    pub fn step_count(&self) -> usize {
        let steps = self.steps.values();
        steps.filter(|step| !matches!(step, Step::End(_))).count()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Defaults {
    pub failed: FailurePolicy,
}

/// What happens when an agents step produces no result: an agent crashed or
/// timed out, or no agent could be chosen.
///
/// Not for a command or source control step. Without a result nobody knows
/// what it did, so it is never repeated by itself and always goes to the owner.
/// A command that ran and failed is a result (`failed`), and follows the step's
/// `on`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FailurePolicy {
    /// Automatic retries of each agent before giving up.
    pub retry: u32,
    pub then: String,
}

impl Default for FailurePolicy {
    fn default() -> Self {
        Self {
            retry: 1,
            then: ASK_OWNER.to_string(),
        }
    }
}

/// Outcome to target: a step's name, or [`ASK_OWNER`].
pub type Outcomes = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Step {
    Agents(AgentsStep),
    Gate(GateStep),
    Command(CommandStep),
    Scm(ScmStep),
    End(EndStep),
}

/// One or more agents given the same task and commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentsStep {
    /// What people read instead of the step's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub stage: TaskStage,
    /// Bot names. Exactly one of `use` and `choose` is set.
    #[serde(rename = "use", default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    /// `lua:<plugin>`: the plugin that picks the bots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choose: Option<String>,
    #[serde(default)]
    pub access: Access,
    /// Left out: `worker` for a step that writes, else `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<Report>,
    #[serde(default)]
    pub wait: Wait,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub combine: Option<Combine>,
    /// Continue the session of this earlier agents step. Left out: a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// How often the run may enter this step without a person's say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_rounds: Option<u32>,
    /// Where the run goes instead once `max_rounds` is used up. Left out:
    /// [`ASK_OWNER`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exhausted: Option<String>,
    #[serde(default)]
    pub on: Outcomes,
}

/// Waits for a person. The keys of `on` are the answers offered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateStep {
    /// What people read instead of the step's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub stage: TaskStage,
    /// The steps whose results on the current commit [`APPROVE`] rests on.
    /// Left out: every `findings` step, and every command step with
    /// `needs_approval: false`, that can run on the way to this gate when the
    /// stage is `awaiting_approval`, and nothing otherwise (approving a plan,
    /// say).
    ///
    /// A result only has to exist: a person may approve despite failed checks
    /// or open findings, which `RunState::evidence` holds for them to see.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires: Option<Vec<String>>,
    #[serde(default)]
    pub on: Outcomes,
}

fn yes() -> bool {
    true
}

/// A command Claudette runs itself, judged by its exit code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandStep {
    /// What people read instead of the step's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub stage: TaskStage,
    /// Program and arguments.
    pub run: Vec<String>,
    /// False says this step may run on code nobody approved: tests, a lint, a
    /// push to the work branch. Left out, it is true, and the step runs only
    /// while a person's answer at a commit gate stands: on that commit, with no
    /// step that writes and no other such gate since. True is the default
    /// because a forgotten `false` only asks a person once too often, while a
    /// forgotten `true` would release code nobody saw.
    #[serde(default = "yes")]
    pub needs_approval: bool,
    /// How long the command may run. Checked and kept, but nothing uses it
    /// until command steps can run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_minutes: Option<u32>,
    #[serde(default)]
    pub on: Outcomes,
}

/// A source control operation. Its outcomes depend on the operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScmStep {
    /// What people read instead of the step's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub stage: TaskStage,
    pub action: String,
    /// As for a [`CommandStep`].
    #[serde(default = "yes")]
    pub needs_approval: bool,
    #[serde(default)]
    pub on: Outcomes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndStep {
    /// What people read instead of the step's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub stage: TaskStage,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    #[default]
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Findings,
    Worker,
    Plan,
    Text,
}

impl Report {
    /// The outcomes such a report can have, best first. Several agents'
    /// combined outcome is the worst any of them gave.
    pub fn outcomes(self) -> &'static [&'static str] {
        match self {
            Self::Findings => &[outcome::CLEAN, outcome::BLOCKING],
            Self::Worker => &[
                outcome::COMPLETED,
                outcome::NEEDS_DECISION,
                outcome::BLOCKED,
            ],
            Self::Plan => &[outcome::READY],
            Self::Text => &[outcome::ANSWERED],
        }
    }
}

/// When a step with several agents ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wait {
    #[default]
    All,
}

/// How several agents' reports become one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    Findings,
}

impl AgentsStep {
    pub fn report(&self) -> Report {
        self.report.unwrap_or(match self.access {
            Access::Write => Report::Worker,
            Access::Read => Report::Text,
        })
    }

    /// The round limit and where the run goes past it.
    pub fn limit(&self) -> Option<(u32, &str)> {
        self.max_rounds
            .map(|max| (max, self.exhausted.as_deref().unwrap_or(ASK_OWNER)))
    }
}

impl Step {
    pub fn title(&self) -> Option<&str> {
        match self {
            Self::Agents(s) => s.title.as_deref(),
            Self::Gate(s) => s.title.as_deref(),
            Self::Command(s) => s.title.as_deref(),
            Self::Scm(s) => s.title.as_deref(),
            Self::End(s) => s.title.as_deref(),
        }
    }

    pub fn stage(&self) -> TaskStage {
        match self {
            Self::Agents(s) => s.stage,
            Self::Gate(s) => s.stage,
            Self::Command(s) => s.stage,
            Self::Scm(s) => s.stage,
            Self::End(s) => s.stage,
        }
    }

    /// Empty for an `end` step.
    pub fn on(&self) -> &Outcomes {
        static NONE: Outcomes = Outcomes::new();
        match self {
            Self::Agents(s) => &s.on,
            Self::Gate(s) => &s.on,
            Self::Command(s) => &s.on,
            Self::Scm(s) => &s.on,
            Self::End(_) => &NONE,
        }
    }

    /// The outcomes this step can have, best first, when its type fixes them.
    pub fn outcomes(&self) -> Option<&'static [&'static str]> {
        match self {
            Self::Agents(s) => Some(s.report().outcomes()),
            Self::Command(_) => Some(&[outcome::PASSED, outcome::FAILED]),
            Self::Gate(_) | Self::Scm(_) | Self::End(_) => None,
        }
    }

    pub fn limit(&self) -> Option<(u32, &str)> {
        match self {
            Self::Agents(s) => s.limit(),
            _ => None,
        }
    }

    /// Whether it may only run on a commit a person answered for.
    pub fn needs_approval(&self) -> bool {
        match self {
            Self::Command(s) => s.needs_approval,
            Self::Scm(s) => s.needs_approval,
            _ => false,
        }
    }

    /// Its result can help a person approve a commit: a review, or a check
    /// that may run before they do.
    pub fn is_evidence(&self) -> bool {
        match self {
            Self::Command(s) => !s.needs_approval,
            Self::Agents(s) => s.report() == Report::Findings,
            _ => false,
        }
    }

    pub fn writes(&self) -> bool {
        matches!(self, Self::Agents(s) if s.access == Access::Write)
    }
}
