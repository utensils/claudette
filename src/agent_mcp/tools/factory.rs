//! Factory tools on the built-in MCP server: the tools a factory's lead
//! drives its factory with, and `report_submit` for workers and reviewers.
//!
//! This module is the authorization boundary between an agent and the
//! factories. It holds no factory logic:
//! - [`caller`] decides what the calling chat session is to the factories.
//!   The session comes from the MCP bridge the call arrived on (one bridge
//!   per session), never from an argument or an environment variable.
//! - [`authorize`] checks the caller may use the tool, parses the arguments
//!   (unknown fields are refused, so a `factory_id` argument is an error),
//!   derives the factory from the caller, and checks that every task and run
//!   id named belongs to that factory. An id of another factory is reported
//!   exactly like a missing one (`not_found`).
//! - The result, a [`FactoryCall`], is executed by the app (Tauri side),
//!   which calls one existing factory function per call and maps the result.
//!
//! [`tools_for`] is what `tools/list` shows a session: the lead tools to the
//! lead of an active or paused factory, `report_submit` to a session with an
//! unsettled worker, reviewer or merge-review run, and nothing to anyone
//! else, so ordinary chats see no factory tools.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::Database;
use crate::factory::FactoryError;
use crate::factory::approval;
use crate::factory::member_asks;
use crate::factory::runs;
use crate::factory::state::{self, NewTask, TaskPatch};
use crate::model::{
    BlockingFinding, Factory, FactoryRun, FactoryStatus, FactoryTask, RoleKind, TaskRisk, TaskStage,
};

// ----- names -----

pub const FACTORY_STATUS: &str = "factory_status";
pub const TASK_CREATE: &str = "task_create";
pub const TASK_UPDATE: &str = "task_update";
pub const TASK_RESTART: &str = "task_restart";
pub const RUN_SPAWN: &str = "run_spawn";
pub const RUN_RESUME: &str = "run_resume";
pub const RUN_STOP: &str = "run_stop";
pub const REVIEW_SPAWN: &str = "review_spawn";
pub const RUN_REPORT: &str = "run_report";
pub const ROLES: &str = "roles";
pub const DECISION_RECORD: &str = "decision_record";
pub const OWNER_ACTION_ADD: &str = "owner_action_add";
pub const LESSON_RECORD: &str = "lesson_record";
pub const REPORT_SUBMIT: &str = "report_submit";
/// The lead decides a member's ask (`crate::factory::member_asks`).
pub const ASK_DECIDE: &str = "ask_decide";
/// `report_submit` as Claude Code names it, for permission lists (D33).
pub const REPORT_SUBMIT_CLAUDE_TOOL: &str = "mcp__claudette__report_submit";

/// The tools only a factory's lead may call.
pub const LEAD_TOOLS: &[&str] = &[
    FACTORY_STATUS,
    TASK_CREATE,
    TASK_UPDATE,
    TASK_RESTART,
    RUN_SPAWN,
    RUN_RESUME,
    RUN_STOP,
    REVIEW_SPAWN,
    RUN_REPORT,
    ROLES,
    DECISION_RECORD,
    OWNER_ACTION_ADD,
    LESSON_RECORD,
    ASK_DECIDE,
];

/// The tools a worker, reviewer or merge-review session may call.
pub const RUN_TOOLS: &[&str] = &[REPORT_SUBMIT];

/// Whether `name` is one of this module's tools.
pub fn is_factory_tool(name: &str) -> bool {
    LEAD_TOOLS.contains(&name) || RUN_TOOLS.contains(&name)
}

// ----- errors -----

/// Codes this module adds to `FactoryError::CODES`.
pub mod codes {
    /// The calling session is not the lead of an active or paused factory.
    pub const NOT_A_FACTORY_LEAD: &str = "not_a_factory_lead";
    /// The calling session has no unsettled worker, reviewer or
    /// merge-review run to report for.
    pub const NO_ACTIVE_RUN: &str = "no_active_run";
    /// The tool name is not a factory tool.
    pub const UNKNOWN_TOOL: &str = "unknown_tool";
    /// A move to `done` without the owner's approval (D32). Also a
    /// `FactoryError` code, so it is not in [`ALL`].
    pub const APPROVAL_REQUIRED: &str = crate::factory::approval::APPROVAL_REQUIRED;
    pub const ALL: &[&str] = &[NOT_A_FACTORY_LEAD, NO_ACTIVE_RUN, UNKNOWN_TOOL];
}

/// A refused tool call, returned to the agent as `{code, message}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolError {
    pub code: String,
    pub message: String,
}

impl ToolError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }

    /// The JSON text the agent sees.
    pub fn to_json_string(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| format!("{}: {}", self.code, self.message))
    }

    fn not_a_lead() -> Self {
        Self::new(
            codes::NOT_A_FACTORY_LEAD,
            "this session is not the lead of an active or paused factory",
        )
    }

    fn no_active_run() -> Self {
        Self::new(
            codes::NO_ACTIVE_RUN,
            "this session has no unsettled worker or reviewer run to report for",
        )
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid", message)
    }
}

impl std::fmt::Display for ToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl From<FactoryError> for ToolError {
    fn from(e: FactoryError) -> Self {
        let body = e.to_body();
        Self::new(body.code, body.message)
    }
}

impl From<rusqlite::Error> for ToolError {
    fn from(e: rusqlite::Error) -> Self {
        FactoryError::from(e).into()
    }
}

type ToolResult<T> = Result<T, ToolError>;

// ----- the caller -----

/// What the calling chat session is to the factories.
#[derive(Debug, Clone, PartialEq)]
pub enum Caller {
    /// The lead session of an active or paused factory.
    Lead(Factory),
    /// A session with an unsettled implement, fix, review or merge-review run.
    Run(FactoryRun),
    /// Anything else, including the lead of a completed or archived factory
    /// and other tabs in a lead's workspace.
    Other,
}

/// Decide what `chat_session_id` is, from its newest unsettled run. A lead
/// is the session of a factory's unsettled lead run (the lead run lives as
/// long as the factory, D22) whose factory is active or paused.
pub fn caller(db: &Database, chat_session_id: &str) -> ToolResult<Caller> {
    let Some(run) = runs::run_for_session(db, chat_session_id)? else {
        return Ok(Caller::Other);
    };
    match run.role_kind {
        RoleKind::Lead => {
            let factory = state::get_factory(db, &run.factory_id)?;
            if is_running(factory.status) {
                Ok(Caller::Lead(factory))
            } else {
                Ok(Caller::Other)
            }
        }
        RoleKind::Implement | RoleKind::Fix | RoleKind::Review | RoleKind::MergeReview => {
            Ok(Caller::Run(run))
        }
    }
}

/// The factory tools `tools/list` shows `chat_session_id`. A harness lists
/// tools once per process, and a session is reused for a fix round, so
/// `report_submit` is listed to every session that has ever had a worker,
/// reviewer or merge-review run, not only while one is unsettled. Calling
/// it still needs an unsettled run ([`authorize`]).
pub fn listing(db: &Database, chat_session_id: &str) -> ToolResult<Vec<Value>> {
    let names: &[&str] = match caller(db, chat_session_id)? {
        Caller::Lead(_) => LEAD_TOOLS,
        Caller::Run(_) => RUN_TOOLS,
        Caller::Other => {
            let worked = db
                .list_factory_runs_for_session(chat_session_id)?
                .iter()
                .any(|r| r.role_kind != RoleKind::Lead);
            if worked { RUN_TOOLS } else { &[] }
        }
    };
    Ok(schemas::entries(names))
}

fn is_running(status: FactoryStatus) -> bool {
    matches!(status, FactoryStatus::Active | FactoryStatus::Paused)
}

// ----- tool definitions (in `schemas.rs`) -----

mod schemas;
#[cfg(test)]
use schemas::worker_report_example;
pub use schemas::{ToolDef, definitions, reviewer_report_submit_example, tools_for};

// ----- arguments -----

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCreateArgs {
    title: String,
    #[serde(default)]
    spec: String,
    #[serde(default)]
    acceptance: Vec<String>,
    #[serde(default)]
    out_of_scope: String,
    #[serde(default)]
    risk: Option<TaskRisk>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    hot_files: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskRestartArgs {
    task_id: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskUpdateArgs {
    task_id: String,
    title: Option<String>,
    spec: Option<String>,
    acceptance: Option<Vec<String>>,
    out_of_scope: Option<String>,
    risk: Option<TaskRisk>,
    depends_on: Option<Vec<String>>,
    hot_files: Option<Vec<String>>,
    issue_number: Option<i64>,
    issue_url: Option<String>,
    pr_number: Option<i64>,
    pr_url: Option<String>,
    blocked_reason: Option<String>,
    unblock: Option<bool>,
    stage: Option<TaskStage>,
    stage_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunSpawnArgs {
    task_id: String,
    role_id: String,
    choice_reason: Option<String>,
    #[serde(default)]
    risks: Vec<String>,
    #[serde(default)]
    decided: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunResumeArgs {
    run_id: String,
    #[serde(default)]
    blocking_findings: Vec<BlockingFinding>,
    note: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunStopArgs {
    run_id: String,
    reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewSpawnArgs {
    task_id: String,
    role_id: Option<String>,
    #[serde(default)]
    risks: Vec<String>,
    #[serde(default)]
    decided: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunIdArgs {
    run_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionArgs {
    text: String,
    reason: Option<String>,
    task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TextArgs {
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnerActionArgs {
    text: String,
    task_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    report: Value,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AskDecideArgs {
    ask_id: String,
    decision: member_asks::Decision,
    answer: Option<String>,
    answers: Option<std::collections::BTreeMap<String, String>>,
    reason: String,
}

fn parse<T: DeserializeOwned>(tool: &str, args: Value) -> ToolResult<T> {
    // A call with no arguments arrives as null.
    let args = if args.is_null() { json!({}) } else { args };
    serde_json::from_value(args)
        .map_err(|e| ToolError::invalid(format!("{tool}: invalid arguments: {e}")))
}

// ----- authorized calls -----

/// A task's issue and pull-request links. `None` leaves a field unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskLink {
    pub issue_number: Option<i64>,
    pub issue_url: Option<String>,
    pub pr_number: Option<i64>,
    pub pr_url: Option<String>,
}

impl TaskLink {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// An authorized, parsed tool call. Factory ids come from the caller, and
/// every task and run id has been checked to belong to that factory.
#[derive(Debug, Clone, PartialEq)]
pub enum FactoryCall {
    Status {
        factory_id: String,
    },
    TaskCreate {
        task: NewTask,
    },
    TaskUpdate {
        factory_id: String,
        task_id: String,
        /// `None` when no definition field changes.
        patch: Option<TaskPatch>,
        link: Option<TaskLink>,
        /// `Some(Some(reason))` blocks, `Some(None)` clears.
        blocked: Option<Option<String>>,
        stage: Option<(TaskStage, Option<String>)>,
    },
    TaskRestart {
        factory_id: String,
        task_id: String,
        reason: String,
    },
    RunSpawn {
        factory_id: String,
        task_id: String,
        role_id: String,
        choice_reason: Option<String>,
        risks: Vec<String>,
        decided: Vec<String>,
    },
    RunResume {
        factory_id: String,
        run_id: String,
        blocking_findings: Vec<BlockingFinding>,
        note: Option<String>,
    },
    RunStop {
        factory_id: String,
        run_id: String,
        reason: Option<String>,
    },
    ReviewSpawn {
        factory_id: String,
        task_id: String,
        role_id: Option<String>,
        risks: Vec<String>,
        decided: Vec<String>,
    },
    RunReport {
        factory_id: String,
        run_id: String,
    },
    Roles {
        factory_id: String,
    },
    DecisionRecord {
        factory_id: String,
        /// The task the decision is about, if any; a task of the factory.
        task_id: Option<String>,
        text: String,
        reason: Option<String>,
    },
    OwnerActionAdd {
        factory_id: String,
        task_id: Option<String>,
        text: String,
    },
    LessonRecord {
        factory_id: String,
        text: String,
    },
    /// Decide a member's ask. The executor checks the ask is pending and
    /// belongs to `factory_id` (the asks live in memory, not in the
    /// database this check reads).
    AskDecide {
        factory_id: String,
        ask_id: String,
        decision: member_asks::Decision,
        answer: Option<member_asks::AskAnswer>,
        reason: String,
    },
    /// Settles the session's own run; the executor identifies the run by
    /// this session, never by an id from the agent.
    ReportSubmit {
        chat_session_id: String,
        report: Value,
    },
}

/// `task_id` as a task of `factory`; another factory's task is `not_found`,
/// exactly like a missing one.
fn owned_task(db: &Database, factory: &Factory, task_id: &str) -> ToolResult<FactoryTask> {
    match db.get_factory_task(task_id)? {
        Some(task) if task.factory_id == factory.id => Ok(task),
        _ => Err(FactoryError::not_found("task", task_id).into()),
    }
}

/// `run_id` as a run of `factory`; another factory's run is `not_found`.
fn owned_run(db: &Database, factory: &Factory, run_id: &str) -> ToolResult<FactoryRun> {
    match db.get_factory_run(run_id)? {
        Some(run) if run.factory_id == factory.id => Ok(run),
        _ => Err(FactoryError::not_found("run", run_id).into()),
    }
}

fn owned_tasks(db: &Database, factory: &Factory, ids: &[String]) -> ToolResult<()> {
    for id in ids {
        owned_task(db, factory, id)?;
    }
    Ok(())
}

/// Authorize `chat_session_id` to call `tool` with `args`, and parse them.
/// Read-only: nothing is written whatever the outcome.
///
/// Order: an unknown tool, then the caller (an unauthorized caller learns
/// nothing about ids or argument shapes), then the arguments, then id
/// ownership.
pub fn authorize(
    db: &Database,
    chat_session_id: &str,
    tool: &str,
    args: Value,
) -> ToolResult<FactoryCall> {
    if !is_factory_tool(tool) {
        return Err(ToolError::new(
            codes::UNKNOWN_TOOL,
            format!("{tool:?} is not a factory tool"),
        ));
    }
    let caller = caller(db, chat_session_id)?;
    if tool == REPORT_SUBMIT {
        let Caller::Run(_) = caller else {
            return Err(ToolError::no_active_run());
        };
        let ReportArgs { report } = parse(tool, args)?;
        // Some models pass the report as a JSON string.
        let report = match report {
            Value::String(text) => serde_json::from_str(&text).map_err(|e| {
                ToolError::invalid(format!("report_submit: report is not JSON: {e}"))
            })?,
            other => other,
        };
        return Ok(FactoryCall::ReportSubmit {
            chat_session_id: chat_session_id.to_string(),
            report,
        });
    }
    let Caller::Lead(factory) = caller else {
        return Err(ToolError::not_a_lead());
    };
    let factory_id = factory.id.clone();
    let call = match tool {
        FACTORY_STATUS => {
            parse::<NoArgs>(tool, args)?;
            FactoryCall::Status { factory_id }
        }
        ROLES => {
            parse::<NoArgs>(tool, args)?;
            FactoryCall::Roles { factory_id }
        }
        TASK_CREATE => {
            let a: TaskCreateArgs = parse(tool, args)?;
            owned_tasks(db, &factory, &a.depends_on)?;
            FactoryCall::TaskCreate {
                task: NewTask {
                    factory_id,
                    title: a.title,
                    spec: a.spec,
                    acceptance: a.acceptance,
                    out_of_scope: a.out_of_scope,
                    risk: a.risk,
                    depends_on: a.depends_on,
                    hot_files: a.hot_files,
                    depends_on_index: Vec::new(),
                },
            }
        }
        TASK_UPDATE => task_update(db, &factory, parse(tool, args)?)?,
        TASK_RESTART => {
            let a: TaskRestartArgs = parse(tool, args)?;
            owned_task(db, &factory, &a.task_id)?;
            crate::factory::task_restart::clean_reason(&a.reason)?;
            FactoryCall::TaskRestart {
                factory_id,
                task_id: a.task_id,
                reason: a.reason,
            }
        }
        RUN_SPAWN => {
            let a: RunSpawnArgs = parse(tool, args)?;
            owned_task(db, &factory, &a.task_id)?;
            FactoryCall::RunSpawn {
                factory_id,
                task_id: a.task_id,
                role_id: a.role_id,
                choice_reason: a.choice_reason,
                risks: a.risks,
                decided: a.decided,
            }
        }
        RUN_RESUME => {
            let a: RunResumeArgs = parse(tool, args)?;
            owned_run(db, &factory, &a.run_id)?;
            FactoryCall::RunResume {
                factory_id,
                run_id: a.run_id,
                blocking_findings: a.blocking_findings,
                note: a.note,
            }
        }
        RUN_STOP => {
            let a: RunStopArgs = parse(tool, args)?;
            owned_run(db, &factory, &a.run_id)?;
            FactoryCall::RunStop {
                factory_id,
                run_id: a.run_id,
                reason: a.reason,
            }
        }
        REVIEW_SPAWN => {
            let a: ReviewSpawnArgs = parse(tool, args)?;
            owned_task(db, &factory, &a.task_id)?;
            FactoryCall::ReviewSpawn {
                factory_id,
                task_id: a.task_id,
                role_id: a.role_id,
                risks: a.risks,
                decided: a.decided,
            }
        }
        RUN_REPORT => {
            let a: RunIdArgs = parse(tool, args)?;
            owned_run(db, &factory, &a.run_id)?;
            FactoryCall::RunReport {
                factory_id,
                run_id: a.run_id,
            }
        }
        DECISION_RECORD => {
            let a: DecisionArgs = parse(tool, args)?;
            if let Some(task_id) = &a.task_id {
                owned_task(db, &factory, task_id)?;
            }
            FactoryCall::DecisionRecord {
                factory_id,
                task_id: a.task_id,
                text: a.text,
                reason: a.reason,
            }
        }
        OWNER_ACTION_ADD => {
            let a: OwnerActionArgs = parse(tool, args)?;
            if let Some(task_id) = &a.task_id {
                owned_task(db, &factory, task_id)?;
            }
            FactoryCall::OwnerActionAdd {
                factory_id,
                task_id: a.task_id,
                text: a.text,
            }
        }
        LESSON_RECORD => {
            let a: TextArgs = parse(tool, args)?;
            FactoryCall::LessonRecord {
                factory_id,
                text: a.text,
            }
        }
        ASK_DECIDE => {
            let a: AskDecideArgs = parse(tool, args)?;
            let answer = match (a.answer, a.answers) {
                (Some(_), Some(_)) => {
                    return Err(ToolError::invalid(
                        "ask_decide: pass answer or answers, not both",
                    ));
                }
                (Some(text), None) => Some(member_asks::AskAnswer::Text(text)),
                (None, Some(map)) => Some(member_asks::AskAnswer::PerQuestion(map)),
                (None, None) => None,
            };
            if a.reason.trim().is_empty() {
                return Err(ToolError::invalid(
                    "ask_decide: give a reason; the owner reads it in the task's story",
                ));
            }
            if answer.is_some() != (a.decision == member_asks::Decision::Answer) {
                return Err(ToolError::invalid(
                    "ask_decide: answer (or answers) goes with decision \"answer\", and only with it",
                ));
            }
            FactoryCall::AskDecide {
                factory_id,
                ask_id: a.ask_id,
                decision: a.decision,
                answer,
                reason: a.reason,
            }
        }
        _ => unreachable!("every lead tool is matched above"),
    };
    Ok(call)
}

/// D32: an agent moves a task to `done` only with the owner's approval of
/// its current round in `awaiting_approval`. The CLI and the UI are the
/// owner's own surfaces and do not come through here. This early check
/// gives the refusal before anything runs; the move itself checks again
/// inside its write transaction (`state::move_task_for_agent`), because
/// the owner can withdraw an approval in between.
fn require_approval(db: &Database, factory: &Factory, task_id: &str) -> ToolResult<()> {
    match approval::task_approval(db, &factory.id, task_id)?.refusal(task_id) {
        None => Ok(()),
        Some(message) => Err(ToolError::new(codes::APPROVAL_REQUIRED, message)),
    }
}

fn task_update(db: &Database, factory: &Factory, a: TaskUpdateArgs) -> ToolResult<FactoryCall> {
    owned_task(db, factory, &a.task_id)?;
    if let Some(deps) = &a.depends_on {
        owned_tasks(db, factory, deps)?;
    }
    let blocked = match (a.blocked_reason, a.unblock) {
        (Some(_), Some(true)) => {
            return Err(ToolError::invalid(
                "task_update: pass blocked_reason or unblock, not both",
            ));
        }
        (Some(reason), _) => Some(Some(reason)),
        (None, Some(true)) => Some(None),
        (None, _) => None,
    };
    if a.stage_reason.is_some() && a.stage.is_none() {
        return Err(ToolError::invalid(
            "task_update: stage_reason needs a stage",
        ));
    }
    let patch = TaskPatch {
        title: a.title,
        spec: a.spec,
        acceptance: a.acceptance,
        out_of_scope: a.out_of_scope,
        risk: a.risk,
        depends_on: a.depends_on,
        hot_files: a.hot_files,
    };
    let link = TaskLink {
        issue_number: a.issue_number,
        issue_url: a.issue_url,
        pr_number: a.pr_number,
        pr_url: a.pr_url,
    };
    let stage = a.stage.map(|s| (s, a.stage_reason));
    if let Some((TaskStage::Done, _)) = &stage {
        require_approval(db, factory, &a.task_id)?;
    }
    let patch = (patch != TaskPatch::default()).then_some(patch);
    let link = (!link.is_empty()).then_some(link);
    if patch.is_none() && link.is_none() && blocked.is_none() && stage.is_none() {
        return Err(ToolError::invalid(
            "task_update: nothing to change; pass at least one field besides task_id",
        ));
    }
    Ok(FactoryCall::TaskUpdate {
        factory_id: factory.id.clone(),
        task_id: a.task_id,
        patch,
        link,
        blocked,
        stage,
    })
}

#[cfg(test)]
mod tests;
