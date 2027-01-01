//! Carries out what runs ask for, over an [`AgentHost`], and brings results
//! back as events. The one launcher for every run, whatever started it.
//!
//! The database decides, this module acts:
//!
//! - **Exactly once.** An action is claimed in the database before anything is
//!   done for it, and [`WorkflowRuntime`] keeps two tasks of this process from
//!   working on one claim.
//! - **Settle first, then stop.** A run or an agent is over in the database
//!   before its session is stopped, so the turn end that causes changes
//!   nothing.
//! - **A session is recorded before its first message** ([`Executor::launch`]).
//!   After a restart, an agent without one never began, and its action is
//!   carried out as if new. One with a session goes on in that session: with
//!   the request if the chat is empty, and otherwise with a message to
//!   continue. It never gets a second session.
//!
//! **A bot that edits files** gets every message through [`Executor::send_if`],
//! which asks [`WorkspaceTurns`] for the workspace's turn first. While somebody
//! else works, its action stays claimed and its run says what it waits for.
//! [`Executor::watch_turns`] tries again as soon as that may have changed.
//!
//! **A step with several agents** ends when each has an answer or is out of
//! tries. [`step`] has what they need beyond that, and [`choose`] lets a plugin
//! name them. A run that asks the owner
//! waits for [`Executor::answer_run_question`]; its question is nobody's to claim.
//!
//! What a quit leaves behind, [`Executor::tick`] and [`Executor::drive`] pick
//! up: runs that never started, claims, agents out of time, `cancel` actions,
//! and runs whose chat or workspace was archived or put to sleep ([`sleep`] says
//! which). The one thing nobody cleans up is an empty chat tab, when the app dies
//! between creating it and recording it.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, Utc};
use serde_json::Value;
use tokio::sync::Semaphore;

pub(super) use self::bot::BotCopy;
use super::event::{Action, ActionKind, Event, Ignored, LateAnswer};
use super::state::Position;
use super::store::{self, Applied, ClaimOwner, OpenAction, StoreError};
use super::workspace_turn::{Blocked, Editor, EditorKind, Taking, WorkspaceTurns};
use crate::agent_host::deadline::{DeadlineState, deadline_after, deadline_state};
use crate::agent_host::turn::{self, RunPhase, TurnAction, TurnEnd};
use crate::agent_host::{AgentHost, SendSpec};
use crate::bots::BotPermission;
use crate::bots::model::DEFAULT_TIMEOUT_MINUTES;
use crate::db::{Database, StoredText};
use crate::env_provider::ResolvedEnv;
use crate::model::workflow::WorkflowRunAgent;
use crate::model::{RecipeAgent, Workspace, WorkspaceStatus};
use crate::plugin_runtime::host_api::WorkspaceInfo;
use crate::plugin_runtime::{PluginError, PluginRegistry};

pub mod access;
mod action;
mod answer;
mod bot;
mod brief;
mod choose;
mod command;
mod commit;
mod context;
pub mod detail;
mod leftover;
mod output;
pub mod preflight;
mod provider;
mod pull_request;
mod report;
mod runtime;
mod session;
mod sleep;
mod start;
mod start_workflow;
mod step;
mod task;
#[cfg(test)]
mod tests;
mod trust;

pub use answer::{AnswerError, MAX_COMMENT_CHARS};
pub use detail::{Question, RunDetail, run_detail};
use runtime::Busy;
pub use runtime::WorkflowRuntime;
pub(super) use start::has_text_of;
pub use start::{StartBots, StartError};
pub use start_workflow::StartWorkflowError;

/// Why an agent gave no result. The `error` of its row.
pub mod reason {
    pub const TIME_LIMIT: &str = "time_limit";
    pub const TURN_ERROR: &str = "turn_error";
    pub const MISSING_REPORT: &str = "missing_report";
    /// Followed by what was wrong with the last one.
    pub const INVALID_REPORT: &str = "invalid_report";
    /// Followed by the bot of its step that may edit files.
    pub const NOT_READ_ONLY: &str = "not_read_only";
    /// An earlier try of the same bot could not be stopped.
    pub const STILL_RUNNING: &str = "still_running";
    /// A repository's bot, in a workspace that is not (or no longer) trusted.
    pub const WORKSPACE_NOT_TRUSTED: &str = "workspace_not_trusted";
    /// A workflow's step that writes, whose bot may not edit files. Followed by
    /// the bot.
    pub const CANNOT_EDIT: &str = "cannot_edit";
    /// The bot is done, and git could not commit. Followed by what git said.
    pub const COMMIT_FAILED: &str = "commit_failed";
    /// A command or source control action that somebody began and did not end.
    /// For a command that may still run, followed by [`MAY_STILL_RUN`].
    pub const INTERRUPTED: &str = "interrupted";
    pub const MAY_STILL_RUN: &str = "may_still_run";
    /// What the agent's row keeps of its work cannot be read. Followed by why.
    pub const DAMAGED_NOTES: &str = "damaged_notes";
    /// A command that is not the one of its step any more.
    pub const COMMAND_CHANGED: &str = "command_changed";
    /// A command ended without a result. Followed by the code of the
    /// `NoResult` in its `CommandResult`, which says more.
    pub const NO_RESULT: &str = "no_result";
    /// No pull request. Followed by one of
    /// [`pull_request::code`](crate::workflow::pull_request::code). The action's
    /// result says more.
    pub const NO_PULL_REQUEST: &str = "no_pull_request";
    /// This version cannot carry the action out.
    pub const NOT_SUPPORTED: &str = "not_supported";
}

/// Things an agent is told at most once, kept with its row.
const REMINDED: &str = "reminded";
const REPORT_RETURNED: &str = "report_returned";

/// What the app does around a run.
// `async_trait` marks the boxed futures `#[must_use]` again.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait WorkflowEnv: Send + Sync + 'static {
    /// The run changed: a screen that shows it should read it again.
    fn run_updated(&self, run_id: &str);
    /// The run asks the owner something and waits. Called once per question.
    fn needs_owner(&self, run_id: &str);
    /// Make `spec`'s backend and model the ones the session's tab shows.
    fn bind_selection(&self, chat_session_id: &str, spec: &SendSpec);
    /// Whether `agent` would only see a slash command as text.
    fn lacks_slash_commands(&self, agent: &RecipeAgent) -> bool;
    /// A bot that edits files began in the workspace, or its turn is over.
    fn turn_changed(&self, workspace_id: &str);
    /// Wake the workspace, as a chat message does. Does nothing to one that is
    /// awake. Only for a call of the owner.
    async fn wake(&self, workspace_id: &str) -> Result<(), String>;
    /// Whether the app is quitting. That kills the agents, so from then on a
    /// failure says nothing about a bot, and the next launch goes on with it.
    fn closing(&self) -> bool;
    /// The plugins as they are now, for a step whose agents one chooses.
    async fn plugins(&self) -> Arc<PluginRegistry>;
    /// The variables a program of the owner's runs with in the workspace: those
    /// of their shell, and of what sets up the workspace's environment.
    async fn command_env(&self, workspace: &Workspace, repo_path: &str) -> ResolvedEnv;
    /// Ask a source control plugin. Hold a permit of [`Self::scm_calls`].
    async fn call_scm(
        &self,
        provider: &str,
        operation: &str,
        args: Value,
        workspace: WorkspaceInfo,
    ) -> Result<Value, PluginError> {
        let plugins = self.plugins().await;
        plugins
            .call_operation(provider, operation, args, workspace)
            .await
    }
    /// How many such calls the whole app may make at once.
    fn scm_calls(&self) -> Arc<Semaphore>;
    /// A run may have opened a pull request for the workspace, so what the app
    /// knows of it is old. Must not take long.
    fn pull_request_changed(&self, workspace_id: &str);
}

type Done<T = ()> = Result<T, StoreError>;

/// Why a report was not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportError {
    /// No bot is at work in the session.
    NotWorking,
    /// `again` says whether the bot may correct it. If not, its try is over.
    Invalid {
        message: String,
        again: bool,
    },
    Failed(String),
}

impl ReportError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotWorking => "no_active_run",
            Self::Invalid { .. } => "invalid_report",
            Self::Failed(_) => "internal",
        }
    }
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotWorking => write!(f, "this session has no open run to report for"),
            Self::Invalid { message, again } => {
                let next = match again {
                    true => "Correct it and call report_submit once more.",
                    false => "Your try is over; do not call report_submit again.",
                };
                write!(f, "the report is not valid: {message}. {next}")
            }
            Self::Failed(message) => write!(f, "the report could not be saved: {message}"),
        }
    }
}

/// Where a run works.
struct Place {
    workspace: Workspace,
    worktree: String,
    repo_path: String,
    base_branch: Option<String>,
    remote: Option<String>,
}

impl Place {
    /// `None` when nothing may run there: the workspace is archived, asleep or
    /// has no worktree. A bot never wakes a workspace.
    fn of(db: &Database, workspace: Workspace) -> rusqlite::Result<Option<Self>> {
        match workspace.sleeping {
            true => Ok(None),
            false => Self::awake_or_not(db, workspace),
        }
    }

    /// [`Self::of`] for the owner's call, which wakes the workspace.
    fn awake_or_not(db: &Database, workspace: Workspace) -> rusqlite::Result<Option<Self>> {
        let worktree = match (&workspace.status, &workspace.worktree_path) {
            (WorkspaceStatus::Active, Some(path)) => path.clone(),
            _ => return Ok(None),
        };
        let repo = db.get_repository(&workspace.repository_id)?;
        Ok(repo.map(|repo| Self {
            workspace,
            worktree,
            repo_path: repo.path,
            base_branch: repo.base_branch,
            remote: repo.default_remote,
        }))
    }

    async fn base_branch(&self) -> String {
        match &self.base_branch {
            Some(branch) => branch.clone(),
            None => crate::git::default_branch(&self.repo_path, self.remote.as_deref())
                .await
                .unwrap_or_else(|_| "main".into()),
        }
    }
}

/// Cheap to clone and to make: what lasts is in the [`WorkflowRuntime`].
#[derive(Clone)]
pub struct Executor {
    host: Arc<dyn AgentHost>,
    runtime: Arc<WorkflowRuntime>,
    env: Arc<dyn WorkflowEnv>,
}

impl Executor {
    pub fn new(
        host: Arc<dyn AgentHost>,
        runtime: Arc<WorkflowRuntime>,
        env: Arc<dyn WorkflowEnv>,
    ) -> Self {
        Self { host, runtime, env }
    }

    /// Never kept across an await: a connection cannot be shared.
    fn open(&self) -> rusqlite::Result<Database> {
        Database::open(self.host.db_path())
    }

    /// Whose turn it is in each workspace.
    pub fn turns(&self) -> &WorkspaceTurns {
        &self.runtime.turns
    }

    fn apply(&self, run_id: &str, event: &Event, result: Option<&Value>) -> Done<Applied> {
        let db = self.open()?;
        let applied = store::apply_event(&db, run_id, event, result);
        let (changed, over) = match &applied {
            Ok(Applied::Changed(change)) => (true, change.state.is_over()),
            Ok(Applied::Ignored(why)) => (false, *why == Ignored::RunOver),
            Err(e) => (e.ends_run(), e.ends_run()),
        };
        if over {
            self.runtime.forget(run_id);
        }
        if changed {
            // Its bot may be done, or no longer next.
            if let Ok(Some(run)) = db.get_workflow_run(run_id) {
                self.runtime.turns.changed(&run.workspace_id);
            }
            self.env.run_updated(run_id);
        }
        if let Ok(Applied::Changed(change)) = &applied
            && change.actions.iter().any(asks_owner)
        {
            self.env.needs_owner(run_id);
        }
        applied
    }

    // ----- picking up what is left to do -----

    /// Once at launch, before [`Self::tick`]: learn the sessions of earlier
    /// runs, and begin the runs that were saved but not started.
    pub async fn startup(&self) -> Done {
        let runs = {
            let db = self.open()?;
            self.runtime.load_sessions(&db)?;
            db.active_workflow_run_ids()?
        };
        for run in runs {
            if let Err(e) = self.begin_if_new(&run).await {
                warn(&run, "could not start a saved run", &e);
            }
        }
        Ok(())
    }

    async fn begin_if_new(&self, run_id: &str) -> Done {
        let (state, place) = {
            let db = self.open()?;
            let state = store::load(&db, run_id)?.state;
            (state, self.place(&db, run_id)?)
        };
        if state.position != Position::NotStarted {
            return Ok(());
        }
        let Some(place) = place else {
            return self.stop_run(run_id).await;
        };
        self.apply(run_id, &Event::Start, None)?;
        // The branch may have moved since the run was saved. No agent has
        // begun, so this only replaces what they are asked about.
        let base = place.base_branch().await;
        let (commit, _) = self.host.branch_shas(&place.worktree, &base).await;
        self.apply(run_id, &Event::CommitChanged { commit }, None)?;
        Ok(())
    }

    fn place(&self, db: &Database, run_id: &str) -> Done<Option<Place>> {
        let Some(run) = db.get_workflow_run(run_id)? else {
            return Ok(None);
        };
        let workspaces = db.list_workspaces()?;
        let workspace = workspaces.into_iter().find(|w| w.id == run.workspace_id);
        Ok(match workspace {
            Some(workspace) => Place::of(db, workspace)?,
            None => None,
        })
    }

    /// Take over claims a quit left behind, and settle agents out of time and
    /// runs nobody can see any more. Follow it with [`Self::drive`].
    pub async fn tick(&self, now: DateTime<Utc>) -> Done {
        let (abandoned, overdue) = {
            let db = self.open()?;
            for claim in store::recover_claims(&db, self.runtime.owner(), ClaimOwner::is_running)? {
                if let Err(e) = claim.action {
                    warn(&claim.run_id, "could not read a recovered action", &e);
                }
            }
            // Another process on this database may have started bots.
            if let Err(e) = self.runtime.load_sessions(&db) {
                warn("all", "could not reload the bot sessions", &e.into());
            }
            (db.abandoned_workflow_runs()?, self.overdue(&db, now)?)
        };
        let stops = abandoned.iter().map(|run| self.stop_run(run));
        let limits = overdue.iter().map(|agent| self.time_out(agent));
        let (stops, limits) = futures::join!(
            futures::future::join_all(stops),
            futures::future::join_all(limits)
        );
        let runs = abandoned.iter().chain(overdue.iter().map(|a| &a.run_id));
        for (run, done) in runs.zip(stops.into_iter().chain(limits)) {
            if let Err(e) = done {
                warn(run, "could not settle a run", &e);
            }
        }
        if let Err(e) = self.forget_deleted().await {
            warn("all", "could not forget what was deleted", &e);
        }
        let (agents, commands, pull_requests) = futures::join!(
            self.end_left_agents(),
            self.end_left_commands(),
            self.end_left_pull_requests()
        );
        agents.and(commands).and(pull_requests)
    }

    /// The agents this process answers for whose time is up.
    fn overdue(&self, db: &Database, now: DateTime<Utc>) -> Done<Vec<WorkflowRunAgent>> {
        let mut overdue = Vec::new();
        for open in store::open_actions(db)? {
            if !open.claimed || open.holder.as_ref() != Some(self.runtime.owner()) {
                continue;
            }
            // One row that cannot be read must not keep the others running.
            match db.get_workflow_run_agent(&open.run_id, &open.action_id) {
                // One that gave its report is only waiting for its commit.
                Ok(Some(agent)) if out_of_time(&agent, now) => {
                    match db.kept_workflow_report(&open.run_id, &open.action_id) {
                        Ok(None) => overdue.push(agent),
                        Ok(Some(_)) => {}
                        Err(e) => warn(&open.run_id, "could not read a kept report", &e.into()),
                    }
                }
                Ok(_) => {}
                Err(e) => warn(&open.run_id, "could not read an agent", &e.into()),
            }
        }
        Ok(overdue)
    }

    async fn time_out(&self, agent: &WorkflowRunAgent) -> Done {
        self.fail(&agent.run_id, &agent.action_id, reason::TIME_LIMIT)?;
        if let Some(session) = &agent.chat_session_id {
            self.stop_bot(&agent.run_id, &agent.action_id, session)
                .await;
        }
        Ok(())
    }

    /// Carry out every open action of `run_id`, or of every run. Agents of one
    /// step begin at the same time.
    pub async fn drive(&self, run_id: Option<&str>) {
        self.drive_except(run_id, None).await;
    }

    /// `stopping` is a session whose caller is stopping it already.
    async fn drive_except(&self, run_id: Option<&str>, stopping: Option<&str>) {
        let mut tried = HashSet::new();
        loop {
            // Listed again each time, because a result can ask for more.
            let open = match self.open().map_err(StoreError::from) {
                Ok(db) => store::open_actions(&db),
                Err(e) => Err(e),
            };
            let mut open = match open {
                Ok(open) => open,
                Err(e) => return warn(run_id.unwrap_or("all"), "could not list actions", &e),
            };
            open.retain(|a| {
                run_id.is_none_or(|run| run == a.run_id)
                    && tried.insert((a.run_id.clone(), a.action_id.clone()))
            });
            if open.is_empty() {
                return;
            }
            // What a step no longer needs ends before what replaces it begins.
            let (cancels, work): (Vec<_>, Vec<_>) = open.into_iter().partition(|a| {
                let kind = a.action.as_ref().map(|a| &a.kind);
                matches!(kind, Ok(ActionKind::Cancel { .. }))
            });
            for actions in [cancels, work] {
                let actions = actions.into_iter().map(|a| self.carry_out(a, stopping));
                futures::future::join_all(actions).await;
            }
        }
    }

    async fn carry_out(&self, open: OpenAction, stopping: Option<&str>) {
        let run_id = open.run_id.clone();
        if let Err(e) = self.try_carry_out(open, stopping).await {
            // The claim stays, so the next pass tries again.
            warn(&run_id, "could not carry out an action", &e);
        }
        // Nobody could try a bot that has to wait until now.
        self.runtime.turns.recheck(&run_id);
    }

    async fn try_carry_out(&self, open: OpenAction, stopping: Option<&str>) -> Done {
        let action = open.action?;
        if asks_owner(&action) {
            return Ok(());
        }
        let me = self.runtime.owner();
        // Another running Claudette has the agent; only that one can stop it.
        if let Some(holder) = &open.holder
            && holder != me
            && holder.pid() != std::process::id()
            && holder.is_running()
        {
            return Ok(());
        }
        if open.claimed && open.holder.as_ref() != Some(me) {
            return Ok(());
        }
        if open.claimed && matches!(action.kind, ActionKind::RunAgent { .. }) {
            if self.lost_notes(&open.run_id, &open.action_id).await? {
                return Ok(());
            }
            if self.kept_report(&open.run_id, &open.action_id)?.is_some() {
                // Its agent is done, and what is left is to commit.
                self.runtime.not_sent(&open.run_id, &open.action_id);
            }
        }
        let Some(busy) = self.runtime.begin(&open.run_id, &open.action_id) else {
            return Ok(());
        };
        // Another pass may have settled it or given it back since it was
        // listed. Then it did not begin, or is done.
        if open.claimed
            && !self.open()?.holds_workflow_action(
                &open.run_id,
                &open.action_id,
                &me.to_string(),
            )?
        {
            return Ok(());
        }
        if !open.claimed
            && store::claim_action(&self.open()?, &open.run_id, &open.action_id, me)?.is_none()
        {
            return Ok(());
        }
        if !self
            .earlier_agents_gone(&open.run_id, &action, open.claimed)
            .await?
        {
            return Ok(());
        }
        match &action.kind {
            ActionKind::RunAgent { .. } => {
                // Only now, because another pass may have kept it meanwhile.
                if let Some(report) = self.kept_report(&open.run_id, &open.action_id)? {
                    return self.commit_kept(&open.run_id, &action, &report).await;
                }
                self.launch(&open.run_id, &action, &busy).await
            }
            ActionKind::ChooseAgents { choose } => {
                self.choose_agents(&open.run_id, &action, choose).await
            }
            ActionKind::Cancel { target } => {
                let agent = self.open()?.get_workflow_run_agent(&open.run_id, target)?;
                if let Some(session) = agent.and_then(|a| a.chat_session_id)
                    && stopping != Some(session.as_str())
                {
                    self.stop_bot(&open.run_id, target, &session).await;
                }
                self.runtime.until_committed(&open.run_id, target).await;
                self.end_leftover_commit(&open.run_id, target).await;
                // Also waits for a pull request on its way.
                self.end_command(&open.run_id, target).await?;
                self.end_left_pull_requests().await?;
                store::finish_cancel(&self.open()?, &open.run_id, &open.action_id, me)?;
                Ok(())
            }
            _ => {
                let anew = !open.claimed;
                self.run_action(&open.run_id, &action, anew, &busy).await
            }
        }
    }

    // ----- one agent -----

    /// Give a claimed agent its task.
    async fn launch(&self, run_id: &str, action: &Action, busy: &Busy<'_>) -> Done {
        self.runtime.turns.no_longer_waits(run_id);
        let (run, stored, row, place) = {
            let db = self.open()?;
            let stored = store::load(&db, run_id)?;
            let row = db.get_workflow_run_agent(run_id, &action.id)?;
            let run = db.get_workflow_run(run_id)?;
            (run, stored, row, self.place(&db, run_id)?)
        };
        let (Some(run), Some(row)) = (run, row.filter(|r| r.finished_at.is_none())) else {
            return Ok(());
        };
        let Some(place) = place else {
            self.stop_run_later(run_id)?;
            return Ok(());
        };
        if self.adopt_report(&stored, &row)? {
            // The last agent did the work, and only its commit failed.
            return match self.kept_report(run_id, &action.id)? {
                Some(report) => self.commit_kept(run_id, action, &report).await,
                None => Ok(()),
            };
        }
        let copy = match BotCopy::read(&row.bot_config) {
            Ok(copy) => copy,
            Err(e) => return self.fail(run_id, &action.id, &e),
        };
        if out_of_time(&row, Utc::now()) {
            return self.fail(run_id, &action.id, reason::TIME_LIMIT);
        }
        // Looked at before the bot waits or gets a tab, and again when it is
        // sent to.
        if let Some(why) = trust::refusal(&self.open()?, &copy, &run.workspace_id) {
            return self.fail(run_id, &action.id, why);
        }
        if !self.may_begin(run_id, &row).await? {
            return Ok(());
        }

        let mut turn = Turn {
            workspace_id: run.workspace_id.clone(),
            run_id: run_id.into(),
            action_id: action.id.clone(),
            bot: copy.session_name(),
            goes_on: false,
        };
        // Looked at before the bot gets a tab, and again when it is sent to.
        if copy.edits_files()
            && let Err(blocked) = self.take_turn(&turn).await?
        {
            return self.wait_for(&turn, &blocked);
        }

        let (chat, mut prompt) = self.task(&run, &stored, &row, &copy, &place).await?;
        if self.commit_moved(run_id, action, &row, &place).await? {
            return Ok(());
        }
        turn.goes_on = chat.is_some();
        let mut created = false;
        let session = match (&row.chat_session_id, chat) {
            (Some(session), _) => {
                if self.open()?.count_chat_messages_for_session(session)? > 0 {
                    prompt = bot::resume_prompt(&prompt);
                }
                session.clone()
            }
            (None, Some(chat)) => chat.session,
            (None, None) => {
                created = true;
                let name = copy.session_name();
                match self.host.create_session(&run.workspace_id, &name).await {
                    Ok(session) => session,
                    Err(e) => return self.fail(run_id, &action.id, &e),
                }
            }
        };
        self.runtime.add_bot(&session);

        let minutes = copy.bot.timeout_minutes.unwrap_or(DEFAULT_TIMEOUT_MINUTES);
        let deadline = row
            .deadline
            .clone()
            .or_else(|| deadline_after(Some(minutes), Utc::now()));
        let record = |db: &Database| {
            let me = self.runtime.owner();
            let deadline = deadline.as_deref();
            store::set_agent_session(db, run_id, &action.id, me, &session, deadline)
        };
        let sent = self.send_if(&session, &prompt, &copy, &turn, record).await;
        if !matches!(sent, Ok(Sent::Yes)) && created {
            // Nothing is in the new tab unless the send itself was tried.
            if !matches!(sent, Ok(Sent::Failed(_)))
                && let Err(e) = self.host.archive_session(&session).await
            {
                tracing::warn!(target: "claudette::workflow", run_id, error = %e, "could not close an unused bot tab");
            }
        }
        match sent? {
            Sent::Refused => return Ok(()),
            Sent::NotTrusted(why) => return self.fail(run_id, &action.id, why),
            Sent::Blocked(blocked) => return self.wait_for(&turn, &blocked),
            Sent::Failed(e) => {
                self.fail(run_id, &action.id, &e)?;
                self.stop_bot(run_id, &action.id, &session).await;
                return Ok(());
            }
            // Before anything that can fail: an action that is not marked as
            // sent gets its task again.
            Sent::Yes => busy.sent(),
        }
        self.env.run_updated(run_id);
        // A stop waits only so long for a send. If it gave up, nobody else
        // will stop what just started.
        let row = self.open()?.get_workflow_run_agent(run_id, &action.id)?;
        if row.is_none_or(|r| r.finished_at.is_some() && r.report.is_none()) {
            self.stop_bot(run_id, &action.id, &session).await;
        }
        Ok(())
    }

    /// The workspace's turn, for a bot that edits files, or what it has to wait for.
    async fn take_turn(&self, turn: &Turn) -> Done<Result<Taking, Blocked>> {
        let taken = self.runtime.turns.take(
            self.host.db_path(),
            &turn.workspace_id,
            &turn.run_id,
            &turn.action_id,
            self.host.live_sessions(),
        );
        Ok(taken.await?)
    }

    /// The bot's action stays claimed, and its run says what it waits for.
    fn wait_for(&self, turn: &Turn, blocked: &Blocked) -> Done {
        let blocker = blocked.blocker.to_string();
        let db = self.open()?;
        let known = db.get_workflow_run(&turn.run_id)?;
        let Some(run) = known.filter(|run| run.ended_at.is_none()) else {
            return Ok(());
        };
        let turns = &self.runtime.turns;
        turns.wait(&turn.run_id, &turn.workspace_id, blocked);
        if run.waiting_for.as_ref() != Some(&blocker)
            && db.set_workflow_run_waiting(&turn.run_id, Some(&blocker))?
        {
            self.env.run_updated(&turn.run_id);
        }
        Ok(())
    }

    /// Look after the bots that edit files, until the app shuts down. Run it
    /// once per process. A workspace is looked at when [`WorkspaceTurns`] says
    /// that something changed in it, by one task at a time and each on its own,
    /// so that a slow stop in one does not hold up another.
    ///
    /// Every `safety_net` it looks everywhere: another process can hold a turn,
    /// a stop may have to be repeated, and a bot's time can be up.
    pub async fn watch_turns(&self, safety_net: std::time::Duration) {
        let turns = &self.runtime.turns;
        let mut net = tokio::time::interval(safety_net);
        net.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = turns.closed() => return,
                () = turns.wait_until_due() => {}
                _ = net.tick() => turns.look_everywhere(),
            }
            if self.env.closing() {
                return;
            }
            for look in turns.due() {
                let executor = self.clone();
                tokio::spawn(async move {
                    executor.look(&look.workspace_id, Utc::now()).await;
                    drop(look);
                });
            }
        }
    }

    /// See to the bots that edit files in the workspace: let go of the turn if
    /// it is over, and try again for the runs that wait.
    async fn look(&self, workspace: &str, now: DateTime<Utc>) {
        if self.env.closing() {
            return;
        }
        let turns = &self.runtime.turns;
        if let Some(editor) = turns.given_to(workspace)
            && let Err(e) = self.settle_turn(workspace, &editor, now).await
        {
            warn(&editor.run_id, "could not see to a bot's turn", &e);
        }
        if turns.released(workspace) {
            self.env.turn_changed(workspace);
        }
        let waiting = turns.waiting_in(workspace);
        futures::future::join_all(waiting.iter().map(|run| self.drive(Some(run)))).await;
    }

    async fn settle_turn(&self, workspace: &str, editor: &Editor, now: DateTime<Utc>) -> Done {
        let row = self
            .open()?
            .get_workflow_run_agent(&editor.run_id, &editor.action_id)?;
        if row.as_ref().is_some_and(|r| r.finished_at.is_none()) {
            return Ok(());
        }
        let live = self.host.session(&editor.session_id).await;
        let live = live.unwrap_or_default();
        // The bot gave its result. It may finish its turn, within its time, but
        // what it left in the background would keep everybody else out.
        let late =
            row.is_none_or(|r| deadline_state(r.deadline.as_deref(), now) == DeadlineState::Passed);
        if !live.idle()
            && (!live.busy || live.needs_attention || late)
            && self.runtime.turns.may_stop(workspace, now)
        {
            self.stop_bot(&editor.run_id, &editor.action_id, &editor.session_id)
                .await;
        }
        // Forgets the bot if it is done.
        let live = self.host.live_sessions();
        let turns = &self.runtime.turns;
        turns.editor(self.host.db_path(), workspace, live).await?;
        Ok(())
    }

    /// Send into a bot's session if `may_send` still says so. The session's
    /// send lock is held from that check until the turn has begun, so a stop
    /// either comes first and is seen, or waits and finds the agent.
    ///
    /// A bot that goes on in the chat of an earlier step waits until no turn
    /// runs there, whoever began it. A bot that edits files also needs the
    /// workspace's turn. `may_send` is only asked after that.
    ///
    /// The trust a repository's bot needs is read last, so that the wait for
    /// the lock or the turn cannot make it stale.
    async fn send_if(
        &self,
        session: &str,
        prompt: &str,
        copy: &BotCopy,
        turn: &Turn,
        may_send: impl FnOnce(&Database) -> Done<bool>,
    ) -> Done<Sent> {
        let lock = self.host.session_locks().send_lock(session);
        let _sending = lock.lock().await;
        let live = self.host.session(session);
        let turns = &self.runtime.turns;
        if turn.goes_on
            && let Some(blocked) = turns.taken(&turn.workspace_id, session, live).await
        {
            return Ok(Sent::Blocked(blocked));
        }
        let mut not_trusted = None;
        let may_send = |db: &Database| {
            // During the wait it was closed, or its workspace went to sleep,
            // which the send would wake.
            if !commit::open_chat(db, session)? || asleep(db, session)? {
                return Ok(false);
            }
            not_trusted = trust::refusal_in(db, copy, session);
            if not_trusted.is_some() {
                return Ok(false);
            }
            may_send(db)
        };
        let may_send = match copy.edits_files() {
            false => may_send(&self.open()?)?,
            true => {
                let taking = match self.take_turn(turn).await? {
                    Ok(taking) => taking,
                    Err(blocked) => return Ok(Sent::Blocked(blocked)),
                };
                let editor = Editor {
                    run_id: turn.run_id.clone(),
                    action_id: turn.action_id.clone(),
                    session_id: session.into(),
                    bot: turn.bot.clone(),
                    kind: EditorKind::Bot,
                    left: None,
                };
                match taking.record(&self.open()?, editor, may_send)? {
                    Ok(taken) => taken,
                    Err(blocked) => return Ok(Sent::Blocked(blocked)),
                }
            }
        };
        if !may_send {
            return Ok(not_trusted.map_or(Sent::Refused, Sent::NotTrusted));
        }
        if copy.edits_files() {
            self.env.turn_changed(&turn.workspace_id);
        }
        let spec = copy.send_spec();
        self.env.bind_selection(session, &spec);
        self.runtime.begins(&turn.run_id, &turn.action_id, session);
        // After that, so that the last of several that begin at once does it.
        if !copy.edits_files()
            && let Err(e) = self.nobody_waits(&turn.run_id)
        {
            warn(&turn.run_id, "could not clear what a run waits for", &e);
        }
        Ok(match self.host.send_prompt(session, prompt, &spec).await {
            Ok(()) => Sent::Yes,
            Err(e) => Sent::Failed(e),
        })
    }

    /// The run no longer waits, unless another agent of it has yet to begin.
    fn nobody_waits(&self, run_id: &str) -> Done {
        let db = self.open()?;
        let agents = db.list_workflow_run_agents(run_id)?;
        let mut open = agents.iter().filter(|a| a.finished_at.is_none());
        if open.all(|a| self.runtime.has_begun(run_id, &a.action_id)) {
            db.set_workflow_run_waiting(run_id, None)?;
        }
        Ok(())
    }

    /// Settle a try as failed, unless the app is quitting: then the failure is
    /// most likely the quit's, and settling would lose the run. In a workspace
    /// that was put to sleep or archived it is that one's, so the run is
    /// stopped and nothing is tried again.
    fn fail(&self, run_id: &str, action: &str, reason: &str) -> Done {
        let event = Event::Failed {
            action: action.into(),
            reason: reason.into(),
        };
        self.settle_failed(run_id, &event)
    }

    fn settle_failed(&self, run_id: &str, event: &Event) -> Done {
        self.settle_failed_with(run_id, event, None)
    }

    /// With the report of an agent whose work is done, for the one after it.
    fn settle_failed_with(&self, run_id: &str, event: &Event, report: Option<&Value>) -> Done {
        if self.env.closing() {
            return Ok(());
        }
        if self.place(&self.open()?, run_id)?.is_none() {
            return self.stop_run_later(run_id);
        }
        self.apply(run_id, event, report).map(drop)
    }

    /// Stop what the bot of `action` does in its session, if anything. The only
    /// stop of a session, so that every caller keeps one rule: not if this start
    /// of the app sent the bot nothing. The host knows no agent of an earlier
    /// start, so what it shows in the chat is a person's.
    ///
    /// The agent of a bot that edits files also loses what it left in the
    /// background, or the workspace would stay taken for as long as that runs.
    /// Not while the app is quitting: that kills every agent anyway, and the
    /// host's stop also calls [`Self::on_user_stop`], for a run [`Self::fail`]
    /// left open.
    async fn stop_bot(&self, run_id: &str, action: &str, session: &str) {
        if self.env.closing() || !self.runtime.has_begun(run_id, action) {
            return;
        }
        self.host.session_locks().wait_for_send(session).await;
        let could_not = |e: String| tracing::warn!(target: "claudette::workflow", chat_session_id = %session, error = %e, "could not stop a bot");
        let live = self.host.session(session).await.unwrap_or_default();
        if live.idle() {
            return;
        }
        let bot = self.open().and_then(|db| session_bot(&db, session));
        let edits = bot.is_ok_and(|access| access.is_some_and(|a| a.edits_files()));
        // The ordinary stop only does something to a turn.
        if (live.busy || live.needs_attention || !edits)
            && let Err(e) = self.host.stop_agent(session).await
        {
            could_not(e);
        }
        if edits
            && self
                .host
                .session(session)
                .await
                .is_some_and(|l| l.background)
            && let Err(e) = self.host.stop_background(session).await
        {
            could_not(e);
        }
    }

    // ----- what the agent does -----

    /// The bot in `session` submits its report. A valid one settles its try.
    /// The first invalid one is refused so that the bot can correct it, and
    /// the second ends its try.
    pub async fn submit_report(&self, session: &str, report: &Value) -> Result<(), ReportError> {
        if !self.runtime.may_be_bot(session) {
            return Err(ReportError::NotWorking);
        }
        let lock = self.host.session_locks().turn_end_lock(session);
        let _acting = lock.lock().await;
        let commit = self.answered_commit(session).await?;
        self.take_report(session, report, commit)
    }

    /// `commit` is the one the report is about.
    fn take_report(
        &self,
        session: &str,
        report: &Value,
        commit: Option<String>,
    ) -> Result<(), ReportError> {
        let failed = |e: StoreError| ReportError::Failed(e.to_string());
        let db = self.open().map_err(|e| failed(e.into()))?;
        let row = db.working_workflow_agent(session);
        let row = row
            .map_err(|e| failed(e.into()))?
            .ok_or(ReportError::NotWorking)?;
        let (run_id, action) = (&row.run_id, &row.action_id);
        let kept = db.kept_workflow_report(run_id, action);
        if kept.map_err(|e| failed(e.into()))?.is_some() {
            return Err(ReportError::NotWorking);
        }
        let copy = BotCopy::read(&row.bot_config).map_err(ReportError::Failed)?;
        let run = store::load(&db, run_id).map_err(failed)?;
        let step = match run.workflow.definition().steps.get(&row.step) {
            Some(super::format::Step::Agents(step)) => step.report(),
            _ => return Err(ReportError::NotWorking),
        };
        let outcome = match report::check(copy.bot.answer_format, step, report) {
            Ok(outcome) => outcome,
            Err(message) => {
                let again = db
                    .claim_workflow_agent_note(run_id, action, REPORT_RETURNED)
                    .map_err(|e| failed(e.into()))?;
                if !again {
                    let reason = format!("{}: {message}", reason::INVALID_REPORT);
                    self.fail(run_id, action, &reason).map_err(failed)?;
                }
                return Err(ReportError::Invalid { message, again });
            }
        };
        let unknown = || {
            ReportError::Failed(format!(
                "the workflow does not know the outcome {outcome:?}"
            ))
        };
        if commit::committing_step(&run, &row.step).is_some() {
            if !step.outcomes().contains(&outcome) {
                return Err(unknown());
            }
            return match self.keep_report(&row, report, None).map_err(failed)? {
                true => Ok(()),
                false => Err(ReportError::NotWorking),
            };
        }
        let event = match step::moved(&run, commit.clone()) {
            // The engine takes a commit that comes with an answer for the
            // step's own, and this bot only reads.
            Event::ChooseAgain { commit, .. } if commit != row.commit => Event::ChooseAgain {
                commit,
                answer: Some(LateAnswer {
                    action: action.clone(),
                    outcome: outcome.into(),
                }),
            },
            _ => Event::Finished {
                action: action.clone(),
                outcome: outcome.into(),
                commit,
            },
        };
        match self.apply(run_id, &event, Some(report)).map_err(failed)? {
            Applied::Changed(_) => Ok(()),
            Applied::Ignored(Ignored::UnknownOutcome { .. }) => Err(unknown()),
            Applied::Ignored(_) => Err(ReportError::NotWorking),
        }
    }

    /// A turn that began at `began` ended in `session`. Does nothing, and reads
    /// nothing, for a session no bot worked in.
    pub async fn on_end_of_turn(&self, session: &str, began: Instant, end: TurnEnd) {
        if !self.runtime.may_be_bot(session) {
            return;
        }
        self.runtime.turn_over(session, began);
        if let Err(e) = self.turn_ended(session, began, end).await {
            warn(session, "could not act on a turn end", &e);
        }
    }

    async fn turn_ended(&self, session: &str, began: Instant, end: TurnEnd) -> Done {
        let lock = self.host.session_locks().turn_end_lock(session);
        let _acting = lock.lock().await;
        // Before anything is written: a reminder counts as given once claimed.
        if self.env.closing() {
            return Ok(());
        }
        let row = {
            let db = self.open()?;
            let Some(row) = db.working_workflow_agent(session)? else {
                return Ok(());
            };
            let (run_id, action) = (&row.run_id, &row.action_id);
            if db.damaged_workflow_notes(run_id, action)?.is_some()
                || db.kept_workflow_report(run_id, action)?.is_some()
            {
                // Nothing in this turn can change its result. A commit can take
                // long, and nothing in it needs the lock.
                drop(_acting);
                drop(db);
                self.drive(Some(&row.run_id)).await;
                return Ok(());
            }
            row
        };
        let (run_id, action) = (&row.run_id, &row.action_id);
        // A turn from before the bot's own: of the step that worked in this
        // chat last, or of somebody who wrote there while the bot waits to go
        // on. It says nothing about the bot, however it ended. Only a Stop is
        // meant for the bot.
        if !end.stopped_by_user && !self.runtime.is_of(run_id, action, began) {
            return Ok(());
        }
        match turn::decide_turn_end(RunPhase::Running, end).action {
            // The session asks its question itself, through the ordinary
            // attention notification.
            TurnAction::Ignore | TurnAction::MarkAttention => return Ok(()),
            TurnAction::SettleStopped => return self.stop_run(run_id).await,
            TurnAction::SettleFailed => {
                if turn::newer_turn_running(self.host.session(session).await) {
                    return Ok(());
                }
                self.fail(run_id, action, reason::TURN_ERROR)?;
            }
            TurnAction::RemindOrSettle => {
                if !turn::may_remind(self.host.session(session).await) {
                    return Ok(());
                }
                if let Some(reason) = self.remind(session, &row).await? {
                    if turn::newer_turn_running(self.host.session(session).await) {
                        return Ok(());
                    }
                    self.fail(run_id, action, &reason)?;
                }
            }
        }
        self.drive(Some(run_id)).await;
        Ok(())
    }

    /// Ask once for the missing report. Returns why the try is over instead,
    /// if it is.
    async fn remind(&self, session: &str, row: &WorkflowRunAgent) -> Done<Option<String>> {
        let copy = match BotCopy::read(&row.bot_config) {
            Ok(copy) => copy,
            Err(e) => return Ok(Some(e)),
        };
        let run = self.open()?.get_workflow_run(&row.run_id)?;
        let Some(run) = run else {
            return Ok(Some(reason::MISSING_REPORT.into()));
        };
        let turn = Turn {
            workspace_id: run.workspace_id,
            run_id: row.run_id.clone(),
            action_id: row.action_id.clone(),
            bot: copy.session_name(),
            goes_on: false,
        };
        let finish = copy.finish();
        let first_time = |db: &Database| {
            Ok(db.claim_workflow_agent_note(&row.run_id, &row.action_id, REMINDED)?)
        };
        let prompt = turn::report_reminder(&finish);
        Ok(
            match self
                .send_if(session, &prompt, &copy, &turn, first_time)
                .await?
            {
                Sent::Yes => None,
                // It had the turn, so only its own session can be in the way.
                // The end of what goes on there comes back here.
                Sent::Blocked(_) => None,
                Sent::Refused => Some(reason::MISSING_REPORT.into()),
                Sent::NotTrusted(why) => Some(why.into()),
                Sent::Failed(e) => Some(e),
            },
        )
    }

    // ----- stopping -----

    /// Stop a run and the agents it has at work. Does nothing to one that is
    /// over.
    pub async fn stop_run(&self, run_id: &str) -> Done {
        self.stop_run_except(run_id, None).await
    }

    async fn stop_run_except(&self, run_id: &str, stopping: Option<&str>) -> Done {
        self.stop_run_later(run_id)?;
        self.drive_except(Some(run_id), stopping).await;
        Ok(())
    }

    /// Settle the run. Its agents stop when its actions are carried out.
    fn stop_run_later(&self, run_id: &str) -> Done {
        self.apply(run_id, &Event::Stop, None).map(drop)
    }

    /// The owner pressed Stop in `session`, and the caller stops its agent.
    /// Call it before that, so that the run is over when the turn ends. While
    /// the app is quitting it does nothing, and the next launch goes on.
    pub async fn on_user_stop(&self, session: &str) {
        if self.env.closing() || !self.runtime.may_be_bot(session) {
            return;
        }
        let stopped = async {
            let db = self.open()?;
            let row = db.working_workflow_agent(session)?;
            // One that gave its report is done, and only its chat is stopped:
            // by the owner, or by us before its changes are committed.
            let row = match row {
                Some(row)
                    if (db.damaged_workflow_notes(&row.run_id, &row.action_id)?).is_none()
                        && (db.kept_workflow_report(&row.run_id, &row.action_id)?).is_some() =>
                {
                    None
                }
                row => row,
            };
            drop(db);
            match row {
                Some(row) => self.stop_run_except(&row.run_id, Some(session)).await,
                None => Ok(()),
            }
        };
        if let Err(e) = stopped.await {
            warn(session, "could not stop a bot's run", &e);
        }
    }

    /// `session` is being closed: stop the runs that need it, which are those
    /// started from it and the one whose agent works in it.
    pub async fn on_session_closed(&self, session: &str) {
        if self.runtime.may_be_needed(session) {
            self.stop_all(|db| db.active_workflow_runs_of_session(session))
                .await;
        }
    }

    /// Stop every run of a workspace that is being archived, also those that
    /// wait. For sleep, see [`Self::sleep_workspace_runs`].
    pub async fn stop_workspace_runs(&self, workspace_id: &str) {
        self.stop_all(|db| db.active_workflow_runs_of_workspace(workspace_id))
            .await;
    }

    /// [`Self::stop_workspace_runs`] without waiting for the agents, for a
    /// workspace about to be deleted: the caller ends their sessions. If the
    /// delete fails, the next [`Self::drive`] stops them.
    pub fn settle_workspace_runs(&self, workspace_id: &str) -> Done {
        for run in self
            .open()?
            .active_workflow_runs_of_workspace(workspace_id)?
        {
            if let Err(e) = self.stop_run_later(&run) {
                warn(&run, "could not stop a run", &e);
            }
        }
        Ok(())
    }

    /// Forget the sessions and workspaces that were deleted. One whose agent is
    /// live, or whose lock somebody holds, is left for the next time.
    pub async fn forget_deleted(&self) -> Done {
        // What is remembered first, then what exists: an id is never used
        // again, so one that is added in between cannot be lost.
        let locks = self.host.session_locks();
        let mut sessions = self.runtime.known_sessions();
        sessions.extend(locks.known());
        let mut workspaces = self.runtime.turns.known();
        let live = self.host.live_sessions().await;
        {
            let db = self.open()?;
            for session in sessions {
                if !live.contains_key(&session) && db.get_chat_session(&session)?.is_none() {
                    self.runtime.forget_session(&session);
                    locks.forget(&session);
                }
            }
            for workspace in db.list_workspaces()? {
                workspaces.remove(&workspace.id);
            }
        }
        for workspace in workspaces {
            let turns = &self.runtime.turns;
            let live = async { live.clone() };
            if turns
                .editor(self.host.db_path(), &workspace, live)
                .await?
                .is_none()
            {
                turns.forget(&workspace);
            }
        }
        Ok(())
    }

    async fn stop_all(&self, runs: impl FnOnce(&Database) -> rusqlite::Result<Vec<String>>) {
        let runs = match self.open().and_then(|db| runs(&db)) {
            Ok(runs) => runs,
            // `tick` finds them once the chat or workspace is archived.
            Err(e) => return warn("unknown", "could not look for runs to stop", &e.into()),
        };
        for run in runs {
            if let Err(e) = self.stop_run(&run).await {
                warn(&run, "could not stop a run", &e);
            }
        }
    }
}

/// What an agent asks for a turn with.
struct Turn {
    workspace_id: String,
    run_id: String,
    action_id: String,
    /// Its name, for people.
    bot: String,
    /// Whether it goes on in the chat of an earlier step.
    goes_on: bool,
}

/// How a send went.
enum Sent {
    Yes,
    /// Somebody else works in the session or the workspace. Nothing was sent.
    Blocked(Blocked),
    /// The agent is over, or was told already. Nothing was sent.
    Refused,
    /// A repository's bot, in a workspace that is not trusted now. Nothing was
    /// sent. Comes with the [`reason`].
    NotTrusted(&'static str),
    Failed(String),
}

/// Whether the session's workspace is asleep.
fn asleep(db: &Database, session: &str) -> rusqlite::Result<bool> {
    let Some(chat) = db.get_chat_session(session)? else {
        return Ok(false);
    };
    let workspaces = db.list_workspaces()?;
    let mut of_chat = workspaces.iter().filter(|w| w.id == chat.workspace_id);
    Ok(of_chat.any(|w| w.sleeping))
}

fn asks_owner(action: &Action) -> bool {
    matches!(action.kind, ActionKind::AskOwner { .. })
}

fn out_of_time(agent: &WorkflowRunAgent, now: DateTime<Utc>) -> bool {
    agent.finished_at.is_none()
        && deadline_state(agent.deadline.as_deref(), now) == DeadlineState::Passed
}

fn warn(run_id: &str, what: &str, error: &StoreError) {
    tracing::warn!(target: "claudette::workflow", run_id, %error, "{what}");
}

/// The access of the bot that works or worked in `session`, or `None` for any
/// other session. The ceiling of every send into it. One whose bot cannot be
/// read has the lowest.
pub fn session_bot(db: &Database, session: &str) -> rusqlite::Result<Option<BotPermission>> {
    Ok(db.workflow_session_bot(session)?.map(stored_access))
}

/// The access in a bot's stored copy: the lowest if it cannot be read.
pub(super) fn stored_access(stored: StoredText) -> BotPermission {
    let copy = stored
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| BotCopy::read(&value).ok());
    copy.map_or(BotPermission::Readonly, |copy| copy.bot.permission)
}
