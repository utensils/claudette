//! The factory methods of the local IPC socket (`claudette factory …`) and,
//! through `remote_host.rs`'s fall-through, of paired remote clients.
//!
//! Two steps, so tests reach both without a Tauri runtime:
//! - [`parse`] turns a method name and its JSON params into a [`Call`]. It
//!   checks required params and types and calls nothing.
//! - [`execute`] makes exactly one call into the existing layers for each
//!   [`Call`]: T6a's management functions ([`manage`]), T6c's lead
//!   operations ([`lead_ops`]), T6b's orchestrator and review spawn, or a
//!   read. There is no factory logic here.
//!
//! Params are snake_case, like every other IPC method. A method whose
//! layer function takes an input struct takes that struct's fields as its
//! params (`factory_create`, `factory_task_create`, `factory_run_spawn`,
//! `factory_run_resume`, `factory_review_spawn`, `factory_task_link`).
//! Errors are [`CommandError`] (`{code, message}`), with the layers' codes.

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use claudette::db::Database;
use claudette::factory::state::{self, FactorySettingsPatch, NewTask, TaskPatch};
use claudette::factory::{FactoryError, runs::SettleResult};
use claudette::model::TaskStage;
use claudette::rpc::RpcResponse;

use super::host::{Host, TauriHost as RunHost};
use super::insights;
use super::lead_ops::{self, LinkInput};
use super::manage::{
    self, CmdResult, CommandError, CreateFactoryInput, FactoryHost as ManageHost,
    TauriHost as ManageTauriHost,
};
use super::orchestrator::{self, OrchResult, ResumeRunInput, SpawnRunInput};
use super::review::{self, SpawnReviewInput};
use crate::state::AppState;

/// Every factory method, in the order the CLI groups them. `ipc.rs`
/// advertises these in `capabilities`.
pub(crate) const METHODS: &[&str] = &[
    "factory_list",
    "factory_get",
    "factory_status",
    "factory_create",
    "factory_update_settings",
    "factory_pause",
    "factory_resume",
    "factory_complete",
    "factory_archive",
    "factory_task_create",
    "factory_task_update",
    "factory_task_move",
    "factory_task_block",
    "factory_task_restart",
    "factory_task_link",
    "factory_backlog_reorder",
    "factory_run_spawn",
    "factory_run_resume",
    "factory_run_stop",
    "factory_review_spawn",
    "factory_run_report",
    "factory_runs",
    "factory_roles",
    "factory_decision_record",
    "factory_owner_action_add",
    "factory_owner_action_complete",
    "factory_lesson_record",
    "factory_events",
    "factory_usage",
    "factory_task_request_changes",
    "factory_insights",
    "factory_overview",
    "factory_run_nudge",
    "factory_describe_review_loop",
    "factory_review_loop_answer",
    "factory_review_loop_override",
    "factory_task_review_rounds",
    "factory_get_overview",
    "factory_task_story",
    "factory_portfolio",
    "factory_link_pr",
];

/// One parsed factory method call.
#[derive(Debug)]
pub(crate) enum Call {
    List,
    Get {
        factory_id: String,
    },
    Status {
        factory_id: String,
    },
    Create(CreateFactoryInput),
    UpdateSettings {
        factory_id: String,
        patch: FactorySettingsPatch,
    },
    Pause {
        factory_id: String,
    },
    /// `from_agent`: an agent may not start a never-started draft.
    Resume {
        factory_id: String,
        from_agent: bool,
    },
    Complete {
        factory_id: String,
    },
    Archive {
        factory_id: String,
        archive_workers: bool,
    },
    /// `from_agent`: the CLI ran inside an agent session, so the task is
    /// not the owner's and does not wake the lead (D42).
    TaskCreate {
        task: NewTask,
        from_agent: bool,
    },
    TaskUpdate {
        task_id: String,
        patch: TaskPatch,
    },
    TaskMove {
        factory_id: String,
        task_id: String,
        to: TaskStage,
        reason: Option<String>,
    },
    /// `reason: None` clears the block.
    TaskBlock {
        factory_id: String,
        task_id: String,
        reason: Option<String>,
    },
    /// `from_agent`: the CLI ran inside an agent session, which may not
    /// start over a task the owner approved (D45).
    TaskRestart {
        factory_id: String,
        task_id: String,
        reason: String,
        from_agent: bool,
    },
    TaskLink {
        factory_id: String,
        task_id: String,
        link: LinkInput,
    },
    BacklogReorder {
        factory_id: String,
        task_ids: Vec<String>,
    },
    RunSpawn(SpawnRunInput),
    RunResume(ResumeRunInput),
    RunStop {
        run_id: String,
        reason: Option<String>,
    },
    ReviewSpawn(SpawnReviewInput),
    RunReport {
        factory_id: String,
        run_id: String,
    },
    Runs {
        factory_id: String,
        task_id: Option<String>,
    },
    Roles {
        factory_id: String,
    },
    DecisionRecord {
        factory_id: String,
        task_id: Option<String>,
        text: String,
        reason: Option<String>,
    },
    OwnerActionAdd {
        factory_id: String,
        text: String,
    },
    OwnerActionComplete {
        factory_id: String,
        action_id: i64,
        note: Option<String>,
    },
    LessonRecord {
        factory_id: String,
        text: String,
    },
    Events {
        factory_id: String,
        after_id: Option<i64>,
        limit: Option<i64>,
    },
    Usage {
        factory_id: String,
    },
    /// The owner asks for changes to a task awaiting approval (D38).
    TaskRequestChanges {
        factory_id: String,
        task_id: String,
        note: String,
    },
    Insights {
        factory_id: String,
    },
    /// `since`: RFC 3339; `None` is the app's local midnight today.
    Overview {
        since: Option<String>,
    },
    /// Steer a check-in into a silent run's turn (T22).
    RunNudge {
        run_id: String,
    },
    /// Read a sentence into a review loop; saves nothing.
    DescribeReviewLoop {
        text: String,
        catalog: Option<claudette::factory::review_loop::DescribeCatalog>,
        repository_id: Option<String>,
    },
    /// The owner answers a review loop that stopped to ask (T24).
    ReviewLoopAnswer {
        factory_id: String,
        task_id: String,
        answer: claudette::factory::review_rounds::LoopAnswer,
        /// The ask the caller answers; see `review_rounds::answer_ask`.
        ask_action_id: Option<i64>,
    },
    /// The owner sets (or with `null`, clears) a task's own review loop.
    ReviewLoopOverride {
        factory_id: String,
        task_id: String,
        review_loop: Option<claudette::factory::review_loop::LoopInput>,
    },
    /// A task's review rounds since its last restart.
    TaskReviewRounds {
        factory_id: String,
        task_id: String,
    },
    /// One factory's Overview (T26). `since`: RFC 3339; `None` is the
    /// app's local midnight today.
    GetOverview {
        factory_id: String,
        since: Option<String>,
    },
    /// One task's story for the drawer (T26).
    TaskStory {
        task_id: String,
    },
    /// The all-factories rows and the inbox line (T26).
    Portfolio {
        since: Option<String>,
    },
    /// Link a factory to its single pull request (integration-branch delivery).
    LinkPr {
        factory_id: String,
        pr_number: Option<i64>,
        pr_url: Option<String>,
    },
}

impl Call {
    /// The method name this call was parsed from.
    #[cfg(test)]
    pub(crate) fn method(&self) -> &'static str {
        match self {
            Self::List => "factory_list",
            Self::Get { .. } => "factory_get",
            Self::Status { .. } => "factory_status",
            Self::Create(_) => "factory_create",
            Self::UpdateSettings { .. } => "factory_update_settings",
            Self::Pause { .. } => "factory_pause",
            Self::Resume { .. } => "factory_resume",
            Self::Complete { .. } => "factory_complete",
            Self::Archive { .. } => "factory_archive",
            Self::TaskCreate { .. } => "factory_task_create",
            Self::TaskUpdate { .. } => "factory_task_update",
            Self::TaskMove { .. } => "factory_task_move",
            Self::TaskBlock { .. } => "factory_task_block",
            Self::TaskRestart { .. } => "factory_task_restart",
            Self::TaskLink { .. } => "factory_task_link",
            Self::BacklogReorder { .. } => "factory_backlog_reorder",
            Self::RunSpawn(_) => "factory_run_spawn",
            Self::RunResume(_) => "factory_run_resume",
            Self::RunStop { .. } => "factory_run_stop",
            Self::ReviewSpawn(_) => "factory_review_spawn",
            Self::RunReport { .. } => "factory_run_report",
            Self::Runs { .. } => "factory_runs",
            Self::Roles { .. } => "factory_roles",
            Self::DecisionRecord { .. } => "factory_decision_record",
            Self::OwnerActionAdd { .. } => "factory_owner_action_add",
            Self::OwnerActionComplete { .. } => "factory_owner_action_complete",
            Self::LessonRecord { .. } => "factory_lesson_record",
            Self::Events { .. } => "factory_events",
            Self::Usage { .. } => "factory_usage",
            Self::TaskRequestChanges { .. } => "factory_task_request_changes",
            Self::Insights { .. } => "factory_insights",
            Self::Overview { .. } => "factory_overview",
            Self::RunNudge { .. } => "factory_run_nudge",
            Self::DescribeReviewLoop { .. } => "factory_describe_review_loop",
            Self::ReviewLoopAnswer { .. } => "factory_review_loop_answer",
            Self::ReviewLoopOverride { .. } => "factory_review_loop_override",
            Self::TaskReviewRounds { .. } => "factory_task_review_rounds",
            Self::GetOverview { .. } => "factory_get_overview",
            Self::TaskStory { .. } => "factory_task_story",
            Self::Portfolio { .. } => "factory_portfolio",
            Self::LinkPr { .. } => "factory_link_pr",
        }
    }
}

// ----- params -----

fn invalid(message: String) -> CommandError {
    FactoryError::Invalid(message).into()
}

fn missing(key: &str) -> CommandError {
    invalid(format!("missing `{key}`"))
}

/// A required param, deserialized. Absent or `null` is "missing".
fn req<T: DeserializeOwned>(p: &Value, key: &str) -> CmdResult<T> {
    match p.get(key) {
        None | Some(Value::Null) => Err(missing(key)),
        Some(v) => {
            serde_json::from_value(v.clone()).map_err(|e| invalid(format!("invalid `{key}`: {e}")))
        }
    }
}

/// An optional param. Absent or `null` is `None`; a wrong type is an error.
fn opt<T: DeserializeOwned>(p: &Value, key: &str) -> CmdResult<Option<T>> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => serde_json::from_value(v.clone())
            .map(Some)
            .map_err(|e| invalid(format!("invalid `{key}`: {e}"))),
    }
}

/// The whole params object as `T`, after checking that each of
/// `required` is a string. The input structs are `serde(default)`, so
/// without this check a missing id would reach the layer as `""`.
fn whole<T: DeserializeOwned>(p: &Value, required: &[&str]) -> CmdResult<T> {
    for key in required {
        req::<String>(p, key)?;
    }
    serde_json::from_value(p.clone()).map_err(|e| invalid(format!("invalid params: {e}")))
}

/// Set by the CLI when it runs inside an agent session
/// (`CLAUDETTE_SESSION_ID`). A guardrail, not a security boundary (D34):
/// any local process can leave it out.
pub(crate) const CALLER_PARAM: &str = "caller_session_id";
pub(crate) const OWNER_ONLY: &str = "owner_only";
pub(crate) const OWNER_ONLY_MESSAGE: &str =
    "this action is the owner's; ask them in the factory's owner actions";

/// Whether this call is the owner's to make (D34): marking an owner action
/// done, asking for changes to a task awaiting approval, moving a task to
/// `done`, completing or archiving the factory, and changing its budget,
/// worker limit, permissions or recipe.
pub(crate) fn owner_only(method: &str, p: &Value) -> bool {
    match method {
        "factory_owner_action_complete"
        | "factory_task_request_changes"
        | "factory_review_loop_answer"
        | "factory_review_loop_override"
        | "factory_complete"
        | "factory_archive" => true,
        "factory_task_move" => p.get("to").and_then(Value::as_str) == Some("done"),
        "factory_update_settings" => ["budget_usd", "max_workers", "permissions", "recipe"]
            .iter()
            .any(|k| p.get("patch").and_then(|patch| patch.get(k)).is_some()),
        _ => false,
    }
}

pub(crate) fn from_an_agent(p: &Value) -> bool {
    p.get(CALLER_PARAM)
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

/// Parse a factory method call. `None` when `method` is not a factory
/// method; `Some(Err)` when a required param is missing, a param has the
/// wrong type, or an agent (`caller_session_id`) asks for an owner-only
/// call. Nothing is called either way.
pub(crate) fn parse(method: &str, p: &Value) -> Option<CmdResult<Call>> {
    let id = |key: &str| req::<String>(p, key);
    let call = || -> CmdResult<Call> {
        Ok(match method {
            "factory_list" => Call::List,
            "factory_get" => Call::Get {
                factory_id: id("factory_id")?,
            },
            "factory_status" => Call::Status {
                factory_id: id("factory_id")?,
            },
            "factory_create" => Call::Create(whole(p, &["repository_id", "name", "goal"])?),
            "factory_update_settings" => Call::UpdateSettings {
                factory_id: id("factory_id")?,
                patch: req(p, "patch")?,
            },
            "factory_pause" => Call::Pause {
                factory_id: id("factory_id")?,
            },
            "factory_resume" => Call::Resume {
                factory_id: id("factory_id")?,
                from_agent: from_an_agent(p),
            },
            "factory_complete" => Call::Complete {
                factory_id: id("factory_id")?,
            },
            "factory_archive" => Call::Archive {
                factory_id: id("factory_id")?,
                archive_workers: req(p, "archive_workers")?,
            },
            "factory_task_create" => Call::TaskCreate {
                task: whole(p, &["factory_id", "title"])?,
                from_agent: from_an_agent(p),
            },
            "factory_task_update" => Call::TaskUpdate {
                task_id: id("task_id")?,
                patch: req(p, "patch")?,
            },
            "factory_task_move" => Call::TaskMove {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                to: req(p, "to")?,
                reason: opt(p, "reason")?,
            },
            "factory_task_block" => Call::TaskBlock {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                reason: opt(p, "reason")?,
            },
            "factory_task_restart" => Call::TaskRestart {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                reason: id("reason")?,
                from_agent: from_an_agent(p),
            },
            "factory_task_link" => Call::TaskLink {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                link: whole(p, &[])?,
            },
            "factory_backlog_reorder" => Call::BacklogReorder {
                factory_id: id("factory_id")?,
                task_ids: req(p, "task_ids")?,
            },
            "factory_run_spawn" => Call::RunSpawn(whole(p, &["factory_id", "task_id", "role_id"])?),
            "factory_run_resume" => Call::RunResume(whole(p, &["run_id"])?),
            "factory_run_stop" => Call::RunStop {
                run_id: id("run_id")?,
                reason: opt(p, "reason")?,
            },
            "factory_review_spawn" => Call::ReviewSpawn(whole(p, &["factory_id", "task_id"])?),
            "factory_run_report" => Call::RunReport {
                factory_id: id("factory_id")?,
                run_id: id("run_id")?,
            },
            "factory_runs" => Call::Runs {
                factory_id: id("factory_id")?,
                task_id: opt(p, "task_id")?,
            },
            "factory_roles" => Call::Roles {
                factory_id: id("factory_id")?,
            },
            "factory_decision_record" => Call::DecisionRecord {
                factory_id: id("factory_id")?,
                task_id: opt(p, "task_id")?,
                text: id("text")?,
                reason: opt(p, "reason")?,
            },
            "factory_owner_action_add" => Call::OwnerActionAdd {
                factory_id: id("factory_id")?,
                text: id("text")?,
            },
            "factory_owner_action_complete" => Call::OwnerActionComplete {
                factory_id: id("factory_id")?,
                action_id: req(p, "action_id")?,
                note: opt(p, "note")?,
            },
            "factory_lesson_record" => Call::LessonRecord {
                factory_id: id("factory_id")?,
                text: id("text")?,
            },
            "factory_events" => Call::Events {
                factory_id: id("factory_id")?,
                after_id: opt(p, "after_id")?,
                limit: opt(p, "limit")?,
            },
            "factory_usage" => Call::Usage {
                factory_id: id("factory_id")?,
            },
            "factory_task_request_changes" => Call::TaskRequestChanges {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                note: id("note")?,
            },
            "factory_insights" => Call::Insights {
                factory_id: id("factory_id")?,
            },
            "factory_overview" => Call::Overview {
                since: opt(p, "since")?,
            },
            "factory_run_nudge" => Call::RunNudge {
                run_id: id("run_id")?,
            },
            "factory_describe_review_loop" => Call::DescribeReviewLoop {
                text: req(p, "text")?,
                catalog: opt(p, "catalog")?,
                repository_id: opt(p, "repository_id")?,
            },
            "factory_review_loop_answer" => Call::ReviewLoopAnswer {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                answer: req(p, "answer")?,
                ask_action_id: opt(p, "ask_action_id")?,
            },
            "factory_review_loop_override" => Call::ReviewLoopOverride {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
                review_loop: opt(p, "review_loop")?,
            },
            "factory_task_review_rounds" => Call::TaskReviewRounds {
                factory_id: id("factory_id")?,
                task_id: id("task_id")?,
            },
            "factory_get_overview" => Call::GetOverview {
                factory_id: id("factory_id")?,
                since: opt(p, "since")?,
            },
            "factory_task_story" => Call::TaskStory {
                task_id: id("task_id")?,
            },
            "factory_portfolio" => Call::Portfolio {
                since: opt(p, "since")?,
            },
            "factory_link_pr" => Call::LinkPr {
                factory_id: id("factory_id")?,
                pr_number: opt(p, "pr_number")?,
                pr_url: opt(p, "pr_url")?,
            },
            _ => unreachable!("checked against METHODS"),
        })
    };
    if !METHODS.contains(&method) {
        return None;
    }
    // Agents propose, people start: creating a factory is the owner's, and
    // the refusal points the agent at `propose_factory`.
    if from_an_agent(p) && method == "factory_create" {
        return Some(Err(CommandError::new(
            super::start::AGENT_CANNOT_START,
            super::start::AGENT_CANNOT_START_MESSAGE,
        )));
    }
    if from_an_agent(p) && owner_only(method, p) {
        return Some(Err(CommandError::new(OWNER_ONLY, OWNER_ONLY_MESSAGE)));
    }
    Some(call())
}

// ----- execute -----

/// A layer result as JSON. A value that cannot be serialized is an error
/// (`internal`), never a `null` success.
fn to_json<T: serde::Serialize>(result: CmdResult<T>) -> CmdResult<Value> {
    serde_json::to_value(result?)
        .map_err(|e| CommandError::new("internal", format!("could not encode the result: {e}")))
}

fn orch<T>(result: OrchResult<T>) -> CmdResult<T> {
    result.map_err(|e| CommandError::new(e.code, e.message))
}

fn settled(result: SettleResult) -> Value {
    json!({ "run": result.run, "newly_settled": result.newly_settled })
}

fn open<M: ManageHost>(mh: &M) -> CmdResult<Database> {
    Database::open(mh.db_path()).map_err(|e| FactoryError::from(e).into())
}

/// Run one parsed call: exactly one call into the existing layers.
/// `mh` is the management/lead-ops host, `oh` the orchestrator's.
pub(crate) async fn execute<M: ManageHost>(mh: &M, oh: &Host, call: Call) -> CmdResult<Value> {
    match call {
        Call::List => to_json(
            open(mh)?
                .list_factories()
                .map_err(|e| FactoryError::from(e).into()),
        ),
        Call::Get { factory_id } => {
            to_json(state::get_factory(&open(mh)?, &factory_id).map_err(CommandError::from))
        }
        Call::Status { factory_id } => {
            to_json(manage::get_factory_status_in(&open(mh)?, &factory_id))
        }
        Call::Create(input) => to_json(manage::create_factory_with(mh, input).await),
        Call::UpdateSettings { factory_id, patch } => {
            to_json(manage::update_factory_settings_with(mh, &factory_id, patch))
        }
        Call::Pause { factory_id } => to_json(manage::pause_factory_with(mh, &factory_id)),
        Call::Resume {
            factory_id,
            from_agent,
        } => to_json(super::start::resume_or_start_factory_with(mh, &factory_id, from_agent).await),
        Call::Complete { factory_id } => {
            to_json(manage::complete_factory_with(mh, &factory_id).await)
        }
        Call::Archive {
            factory_id,
            archive_workers,
        } => to_json(manage::archive_factory_with(mh, &factory_id, archive_workers).await),
        Call::TaskCreate {
            task,
            from_agent: true,
        } => to_json(manage::create_factory_task_with(mh, task)),
        Call::TaskCreate {
            task,
            from_agent: false,
        } => to_json(manage::create_owner_factory_task_with(mh, task)),
        Call::TaskUpdate { task_id, patch } => {
            to_json(manage::update_factory_task_with(mh, &task_id, patch))
        }
        Call::TaskMove {
            factory_id,
            task_id,
            to,
            reason,
        } => to_json(lead_ops::move_task_with(
            mh,
            &factory_id,
            &task_id,
            to,
            reason.as_deref(),
        )),
        Call::TaskBlock {
            factory_id,
            task_id,
            reason,
        } => to_json(lead_ops::set_task_blocked_with(
            mh,
            &factory_id,
            &task_id,
            reason.as_deref(),
        )),
        Call::TaskRestart {
            factory_id,
            task_id,
            reason,
            from_agent,
        } => {
            use claudette::factory::task_restart::RestartBy;
            let by = if from_agent {
                RestartBy::Agent
            } else {
                RestartBy::Owner
            };
            to_json(
                super::task_restart::restart_task_with(mh, oh, &factory_id, &task_id, &reason, by)
                    .await,
            )
        }
        Call::TaskLink {
            factory_id,
            task_id,
            link,
        } => to_json(lead_ops::link_task_with(mh, &factory_id, &task_id, link)),
        Call::BacklogReorder {
            factory_id,
            task_ids,
        } => to_json(manage::reorder_factory_backlog_with(
            mh,
            &factory_id,
            &task_ids,
        )),
        Call::RunSpawn(input) => to_json(orch(orchestrator::spawn_run_with(oh, input).await)),
        Call::RunResume(input) => to_json(orch(
            crate::commands::remote_work::resume_run(oh, input).await,
        )),
        Call::RunStop { run_id, reason } => {
            orch(orchestrator::stop_run_with(oh, &run_id, reason).await).map(settled)
        }
        Call::ReviewSpawn(input) => to_json(orch(review::spawn_review_with(oh, input).await)),
        Call::RunReport { factory_id, run_id } => {
            to_json(lead_ops::run_report_with(mh, &factory_id, &run_id))
        }
        Call::Runs {
            factory_id,
            task_id,
        } => to_json(lead_ops::list_runs_with(
            mh,
            &factory_id,
            task_id.as_deref(),
        )),
        Call::Roles { factory_id } => to_json(lead_ops::role_options_with(mh, &factory_id)),
        Call::DecisionRecord {
            factory_id,
            task_id,
            text,
            reason,
        } => to_json(lead_ops::record_task_decision_with(
            mh,
            &factory_id,
            task_id.as_deref(),
            &text,
            reason.as_deref(),
        )),
        Call::OwnerActionAdd { factory_id, text } => {
            to_json(lead_ops::add_owner_action_with(mh, &factory_id, &text))
        }
        Call::OwnerActionComplete {
            factory_id,
            action_id,
            note,
        } => to_json(manage::complete_factory_owner_action_with(
            mh,
            &factory_id,
            action_id,
            note.as_deref(),
        )),
        Call::LessonRecord { factory_id, text } => {
            to_json(lead_ops::record_lesson_with(mh, &factory_id, &text))
        }
        Call::Events {
            factory_id,
            after_id,
            limit,
        } => to_json(manage::list_factory_events_page_in(
            &open(mh)?,
            &factory_id,
            after_id,
            limit,
        )),
        Call::Usage { factory_id } => {
            to_json(manage::get_factory_usage_in(&open(mh)?, &factory_id))
        }
        Call::TaskRequestChanges {
            factory_id,
            task_id,
            note,
        } => to_json(insights::request_factory_task_changes_with(
            mh,
            &factory_id,
            &task_id,
            &note,
        )),
        Call::Insights { factory_id } => {
            to_json(insights::get_factory_insights_in(&open(mh)?, &factory_id))
        }
        Call::Overview { since } => {
            let since = since.unwrap_or_else(local_midnight);
            to_json(insights::get_factories_overview_in(&open(mh)?, &since))
        }
        Call::RunNudge { run_id } => to_json(orch(super::stall::nudge_run_with(oh, &run_id).await)),
        Call::DescribeReviewLoop {
            text,
            catalog,
            repository_id,
        } => to_json(super::recipes::describe_review_loop_in(
            &open(mh)?,
            &text,
            catalog,
            repository_id.as_deref(),
        )),
        Call::ReviewLoopAnswer {
            factory_id,
            task_id,
            answer,
            ask_action_id,
        } => to_json(super::review_loop::answer_review_loop_with(
            mh,
            &factory_id,
            &task_id,
            answer,
            ask_action_id,
        )),
        Call::ReviewLoopOverride {
            factory_id,
            task_id,
            review_loop,
        } => to_json(super::review_loop::set_task_review_loop_with(
            mh,
            &factory_id,
            &task_id,
            review_loop.as_ref(),
        )),
        Call::TaskReviewRounds {
            factory_id,
            task_id,
        } => to_json(super::review_loop::task_review_rounds_in(
            &open(mh)?,
            &factory_id,
            &task_id,
        )),
        Call::GetOverview { factory_id, since } => to_json(insights::get_factory_overview_in(
            &open(mh)?,
            &factory_id,
            since.as_deref(),
        )),
        Call::TaskStory { task_id } => {
            to_json(insights::get_factory_task_story_in(&open(mh)?, &task_id))
        }
        Call::Portfolio { since } => to_json(insights::get_factories_portfolio_in(
            &open(mh)?,
            since.as_deref(),
        )),
        Call::LinkPr {
            factory_id,
            pr_number,
            pr_url,
        } => to_json(lead_ops::link_factory_pr_with(
            mh,
            &factory_id,
            pr_number,
            pr_url.as_deref(),
        )),
    }
}

/// Today's local midnight, RFC 3339: the app dashboard tile's "today".
fn local_midnight() -> String {
    let now = chrono::Local::now();
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
        .unwrap_or(now)
        .to_rfc3339()
}

/// Parse and run a factory method against `mh` and `oh`. `None` when
/// `method` is not a factory method.
pub(crate) async fn handle<M: ManageHost>(
    mh: &M,
    oh: &Host,
    method: &str,
    params: &Value,
) -> Option<CmdResult<Value>> {
    let call = match parse(method, params)? {
        Ok(call) => call,
        Err(e) => return Some(Err(e)),
    };
    Some(execute(mh, oh, call).await)
}

/// The IPC response for a factory call: an error carries `{code, message}`
/// in `error.data` and the message in `error.message`, so `claudette rpc`
/// and older clients still print it.
pub(crate) fn rpc_response(id: Value, result: CmdResult<Value>) -> RpcResponse {
    match result {
        Ok(value) => RpcResponse::ok(id, value),
        Err(e) => RpcResponse::err_with_data(id, e.message.clone(), json!(e)),
    }
}

/// The same error for a paired remote client: `{code, message}` in `data`,
/// the message in `message`.
pub(crate) fn rpc_error(e: CommandError) -> claudette::rpc::RpcError {
    claudette::rpc::RpcError {
        code: -1,
        message: e.message.clone(),
        data: Some(json!(e)),
    }
}

/// The app's entry point, called by `ipc.rs` for the CLI and for paired
/// remote clients. `None` when `method` is not a factory method.
pub(crate) async fn dispatch(
    app: &AppHandle,
    method: &str,
    params: &Value,
) -> Option<CmdResult<Value>> {
    if !METHODS.contains(&method) {
        // Starting a factory and proposals (`start`, `proposals`).
        if !super::start::ipc_methods().any(|m| *m == method) {
            return None;
        }
        let Some(state) = app.try_state::<AppState>() else {
            return Some(Err(CommandError::new("db", "AppState not initialised")));
        };
        return super::start::dispatch(app, &state.db_path, method, params);
    }
    let Some(state) = app.try_state::<AppState>() else {
        return Some(Err(CommandError::new("db", "AppState not initialised")));
    };
    let mh = ManageTauriHost { app, state: &state };
    let oh = RunHost::for_app(app);
    handle(&mh, &oh, method, params).await
}

#[cfg(test)]
mod tests;
