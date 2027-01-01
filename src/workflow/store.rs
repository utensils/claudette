//! Workflow runs in the database.
//!
//! [`apply_event`] is the only way a run moves. It takes the database's write
//! lock, reads the run, calls the engine, and saves the state, the event and
//! the new actions, all in one transaction: either everything is kept or
//! nothing is, and two callers can never work from the same state.
//!
//! **What a run runs.** [`create_run`] copies the definition and the bots into
//! the run, and nothing updates the copies. [`apply_event`] takes neither, so
//! a later edit cannot reach a run that exists.
//!
//! **Ignored events** (late, repeated or unknown) are not recorded.
//! `workflow_events` holds exactly the events that changed the run, so
//! replaying them gives the stored state.
//!
//! **Unreadable data ends the run.** When the stored definition, bots, state
//! or an action cannot be read in full, or the definition is one the validator
//! refuses now, the run becomes `failed` with the reason and the caller gets a
//! [`StoreError`]. What is stored stays as it was. Nothing is ever replaced by
//! a default, because a default could be an approval that no longer stands.
//!
//! **Actions.** An action is `pending`, then `claimed` by whoever carries it
//! out, and closes as
//!
//! - `done`, in the same transaction as the event with its result. A `cancel`
//!   action has no result, and closes with [`finish_cancel`];
//! - `cancelled`, when the engine withdraws it or the run ends first.
//!
//! **Recovering a claim.** A [`ClaimOwner`] is one start of the app. Several
//! may share a database, so a claim is left behind only when its owner's
//! process is gone. [`recover_claims`] moves such claims to the caller; it does
//! not make them `pending`, because the work may already have begun. Before
//! doing a recovered action, look for what the crash left: an agent whose row
//! has a chat session may have been sent its task, and a command or source
//! control action may have run. "Gone" means that no running Claudette has the
//! process id, or one that started at another time: after a restart of the
//! machine another program may have it, and must not keep the claim.
//!
//! **Deletions.** A deleted workspace takes its runs along. A deleted chat
//! leaves its runs without a chat, and stops those that still needed it: the
//! ones started from it, and the ones with an agent at work in it. Triggers in
//! the migration do that, so it holds for every way a row can be deleted.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::catalog::WorkflowSource;
use super::event::{Action, ActionKind, Event, Ignored, LateAnswer};
use super::executor::access;
use super::format::Step;
use super::state::{Position, RunState, Work};
use super::{DefinitionError, Workflow, apply};
use crate::bots::model::handle_key;
use crate::db::{AgentEnd, Database, NewAgentRow, NewRunRow, StoredRun, StoredText, WorkflowTx};
use crate::model::workflow::{WorkflowAgentStatus, WorkflowOriginKind, WorkflowRunStatus};

/// The shape of what a run stores besides its definition: the [`RunState`], and
/// with it its actions and events. [`decode`] refuses any other shape, so a
/// field added to one of those types ends every active run unless this is raised
/// and the older shape is still read. The migration's `cancel` action has the
/// shape of version 1 for good.
const STATE_VERSION: i64 = 1;

/// The bots a run may use, by the name the definition calls them.
pub type Bots = BTreeMap<String, Value>;

#[derive(Debug)]
pub enum StoreError {
    NoSuchRun {
        run: String,
    },
    /// The run has no copy of this bot. Nothing was saved. If a plugin chose
    /// it, tell the run with [`Event::Failed`].
    MissingBot {
        step: String,
        bot: String,
    },
    /// The stored definition is one this version refuses.
    Definition(Vec<DefinitionError>),
    /// `what` is stored in a form this version cannot read in full.
    Unreadable {
        what: &'static str,
        message: String,
    },
    /// The parts of the run contradict each other.
    Inconsistent {
        message: String,
    },
    /// Another workflow runs in the workspace. Nothing was saved.
    RunActive {
        run: String,
    },
    /// The approval of the workflow's commands ended since the start was
    /// checked. Nothing was saved.
    CommandsNotApproved,
    Database(rusqlite::Error),
}

impl StoreError {
    /// A stable code. Also the `end_reason` of a run this error ended.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoSuchRun { .. } => "not_found",
            Self::MissingBot { .. } => "missing_bot",
            Self::Definition(_) => "invalid_definition",
            Self::Unreadable { .. } => "unreadable",
            Self::Inconsistent { .. } => "inconsistent",
            Self::RunActive { .. } => "workflow_run_active",
            Self::CommandsNotApproved => "commands_need_approval",
            Self::Database(_) => "database",
        }
    }

    /// Whether the run can never go on: trying again gives the same error.
    pub fn ends_run(&self) -> bool {
        matches!(
            self,
            Self::Definition(_) | Self::Unreadable { .. } | Self::Inconsistent { .. }
        )
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchRun { run } => write!(f, "no workflow run `{run}`"),
            Self::MissingBot { step, bot } => {
                write!(f, "step `{step}` uses the bot `{bot}`, which the run lacks")
            }
            Self::Definition(errors) => {
                write!(f, "the run's workflow cannot be used:")?;
                errors.iter().try_for_each(|e| write!(f, " {e};"))
            }
            Self::Unreadable { what, message } => {
                write!(f, "the run's {what} cannot be read: {message}")
            }
            Self::Inconsistent { message } => write!(f, "the run contradicts itself: {message}"),
            Self::RunActive { run } => {
                write!(f, "the workflow run `{run}` is active in this workspace")
            }
            Self::CommandsNotApproved => {
                write!(f, "the workflow runs commands you have not approved")
            }
            Self::Database(e) => write!(f, "workflow storage: {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}

type Stored<T = ()> = Result<T, StoreError>;

/// A run to create, started from a chat.
#[derive(Debug, Clone)]
pub struct NewRun<'a> {
    pub workspace_id: &'a str,
    pub chat_session_id: &'a str,
    pub chat_message_id: Option<&'a str>,
    /// The message that started the run, and the text quoted in it.
    pub message: Option<&'a str>,
    pub quote: Option<&'a str>,
    pub workflow: &'a Workflow,
    /// Every bot the definition names. For a step whose agents a plugin
    /// chooses, every bot it may choose.
    pub bots: &'a Bots,
    /// The branch's head, or `None` when it cannot be read.
    pub commit: Option<&'a str>,
}

/// What makes a run one of a workflow rather than of bots called from a chat.
/// Only in such a run does a step's `access` limit its bots, does Claudette
/// commit, and are bots told about a workflow.
///
/// Stored with the run (`workflow` in `extra_json`), because nothing else tells
/// the two apart: bots called from a chat run a definition too, and anybody may
/// give a workflow its id. A run without it is one of bots, as all runs of
/// earlier versions are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowOrigin {
    pub source: WorkflowSource,
}

#[derive(Serialize, Deserialize)]
struct RunExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow: Option<WorkflowOrigin>,
}

/// Save a new run of bots and return its id. It begins with [`Event::Start`];
/// until then it is active and does nothing.
pub fn create_run(db: &Database, run: &NewRun<'_>) -> Stored<String> {
    insert_run(db, run, None)
}

fn insert_run(db: &Database, run: &NewRun<'_>, origin: Option<&WorkflowOrigin>) -> Stored<String> {
    for (step, spec) in &run.workflow.definition().steps {
        if let Step::Agents(spec) = spec {
            for bot in &spec.agents {
                bot_config(run.bots, step, bot)?;
            }
        }
    }
    let id = uuid::Uuid::new_v4().to_string();
    let state = RunState::new(run.commit.map(str::to_string));
    let extra = origin.map(|origin| {
        encode(&RunExtra {
            workflow: Some(origin.clone()),
        })
    });
    let extra = extra.transpose()?;
    db.insert_workflow_run(&NewRunRow {
        id: &id,
        workspace_id: run.workspace_id,
        origin_kind: WorkflowOriginKind::ChatSession,
        origin_session_id: Some(run.chat_session_id),
        origin_message_id: run.chat_message_id,
        message: run.message,
        quote: run.quote,
        definition: &encode(run.workflow)?,
        bots: &encode(run.bots)?,
        state_version: STATE_VERSION,
        state: &encode(&state)?,
        status: status_of(&state),
        extra: extra.as_deref(),
    })?;
    Ok(id)
}

/// [`create_run`] and [`Event::Start`] in one transaction: after an error there
/// is no run.
pub fn start_run(db: &Database, run: &NewRun<'_>) -> Stored<String> {
    start(db, run, None, |_| Ok(()))
}

/// [`start_run`] for a workflow. Check [`access::read_only_writers`] first.
/// Every bot a step names needs its copy in `bots`, by that name.
///
/// A workspace has one workflow at a time. That is looked at while the write
/// lock is held, so of two starts at once the second finds the first.
pub fn start_workflow_run(
    db: &Database,
    run: &NewRun<'_>,
    origin: &WorkflowOrigin,
) -> Stored<String> {
    start_workflow_run_with(db, run, origin, |_| Ok(()))
}

/// [`start_workflow_run`], and `also` in the same transaction.
pub(super) fn start_workflow_run_with(
    db: &Database,
    run: &NewRun<'_>,
    origin: &WorkflowOrigin,
    also: impl FnOnce(&Database) -> Stored,
) -> Stored<String> {
    start(db, run, Some(origin), also)
}

fn start(
    db: &Database,
    run: &NewRun<'_>,
    origin: Option<&WorkflowOrigin>,
    also: impl FnOnce(&Database) -> Stored,
) -> Stored<String> {
    // Held on `db`'s own connection, so `insert_run` and `also` write inside it.
    let tx = db.workflow_tx()?;
    if origin.is_some()
        && let Some(run) = tx.active_workflow_in(run.workspace_id)?
    {
        return Err(StoreError::RunActive { run });
    }
    let id = insert_run(db, run, origin)?;
    let stored = tx.stored_run(&id)?.ok_or_else(|| no_such_run(&id))?;
    if let Applied::Ignored(why) = advance(&tx, &id, &stored, &Event::Start, None)? {
        return Err(StoreError::Inconsistent {
            message: format!("a new run did not start: {why:?}"),
        });
    }
    also(db)?;
    tx.commit()?;
    Ok(id)
}

/// The parts of a run the engine works on. When something other than the
/// workflow ended the run, `state` is where it was then; `ended_at` of
/// [`Database::get_workflow_run`] says whether it is over.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedRun {
    pub workflow: Workflow,
    pub bots: Bots,
    pub state: RunState,
    /// `None` for bots called from a chat.
    pub origin: Option<WorkflowOrigin>,
}

/// Read a run. An active one that cannot be read ends, as in [`apply_event`].
pub fn load(db: &Database, run_id: &str) -> Stored<LoadedRun> {
    let run = db.stored_workflow_run(run_id)?;
    let run = run.ok_or_else(|| no_such_run(run_id))?;
    match read_run(&run) {
        Err(e) if e.ends_run() && !run.over => {}
        done => return done,
    }
    // Look again under the lock before ending it.
    let tx = db.workflow_tx()?;
    let run = tx.stored_run(run_id)?.ok_or_else(|| no_such_run(run_id))?;
    let read = read_run(&run);
    if let Err(e) = &read
        && e.ends_run()
    {
        end_with(tx, run_id, e)?;
    }
    read
}

/// What an event did.
#[derive(Debug, Clone, PartialEq)]
pub enum Applied {
    Changed(Box<Change>),
    /// Nothing changed and nothing was recorded.
    Ignored(Ignored),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// The event's number within the run, from 1.
    pub seq: i64,
    pub state: RunState,
    /// Now `pending`, in the order to carry them out.
    pub actions: Vec<Action>,
}

/// Apply one event to a run and save what follows from it. See the module's
/// documentation.
///
/// `result` is what came with the event that the engine does not need: an
/// agent's report, or the plugin and version behind a choice of agents. It is
/// saved with the event, so neither can be there without the other. An ignored
/// event's result is dropped.
pub fn apply_event(
    db: &Database,
    run_id: &str,
    event: &Event,
    result: Option<&Value>,
) -> Stored<Applied> {
    let tx = db.workflow_tx()?;
    let run = tx.stored_run(run_id)?.ok_or_else(|| no_such_run(run_id))?;
    if run.over {
        // Also when a deleted chat ended it, which the state does not know.
        return Ok(Applied::Ignored(Ignored::RunOver));
    }
    match advance(&tx, run_id, &run, event, result) {
        Ok(Applied::Changed(change)) => {
            tx.commit()?;
            Ok(Applied::Changed(change))
        }
        Ok(ignored) => Ok(ignored),
        Err(e) => {
            if e.ends_run() {
                end_with(tx, run_id, &e)?;
            }
            Err(e)
        }
    }
}

/// An error that ends the run must come before the first write: it is saved in
/// the same transaction.
fn advance(
    tx: &WorkflowTx<'_>,
    run_id: &str,
    run: &StoredRun,
    event: &Event,
    result: Option<&Value>,
) -> Stored<Applied> {
    let loaded = read_run(run)?;
    let (workflow, state) = (&loaded.workflow, &loaded.state);
    let next = apply(workflow, state, event);
    match next.ignored {
        None => {}
        Some(Ignored::NoSuchStep { step }) => return Err(no_such_step(&step)),
        Some(ignored) => return Ok(Applied::Ignored(ignored)),
    }
    let state_json = encode(&next.state)?;
    let event_json = encode(event)?;

    settle(tx, run_id, state, event, result)?;
    let seq = tx.append_event(run_id, &event_json)?;
    for action in &next.actions {
        save_action(tx, run_id, seq, &next.state, &loaded, action)?;
    }
    // Last, because it closes whatever is still open when the run is over.
    let over = next.state.is_over();
    tx.save_state(run_id, seq, &state_json, status_of(&next.state), over)?;
    Ok(Applied::Changed(Box::new(Change {
        seq,
        state: next.state,
        actions: next.actions,
    })))
}

/// Close the action `event` is the result of. `state` is the one before it.
fn settle(
    tx: &WorkflowTx<'_>,
    run_id: &str,
    state: &RunState,
    event: &Event,
    result: Option<&Value>,
) -> Stored {
    let (Event::ChooseAgain {
        answer: Some(LateAnswer { action, .. }),
        ..
    }
    | Event::Finished { action, .. }
    | Event::Failed { action, .. }
    | Event::CommitFailed { action, .. }
    | Event::AgentsChosen { action, .. }
    | Event::Answered { action, .. }) = event
    else {
        return Ok(());
    };
    let result = result.map(encode).transpose()?;
    let result = result.as_deref();
    // An agent's report goes with the agent.
    let is_agent = work(state, action).is_some_and(|w| w.agent.is_some());
    let action_result = result.filter(|_| !is_agent);
    if !tx.settle_action(run_id, action, "done", action_result)? {
        return Err(StoreError::Inconsistent {
            message: format!("the state waits for `{action}`, which is not open"),
        });
    }
    let end = match event {
        Event::ChooseAgain {
            answer: Some(LateAnswer { outcome, .. }),
            commit,
        }
        | Event::Finished {
            outcome, commit, ..
        } => AgentEnd {
            status: WorkflowAgentStatus::Finished,
            outcome: Some(outcome),
            commit: commit.as_deref(),
            report: result,
            error: None,
        },
        Event::Failed { reason, .. } | Event::CommitFailed { reason, .. } => AgentEnd {
            status: WorkflowAgentStatus::Failed,
            outcome: None,
            commit: None,
            report: result,
            error: Some(reason),
        },
        _ => return Ok(()),
    };
    if is_agent {
        tx.settle_agent(run_id, action, &end)?;
    }
    Ok(())
}

/// Save an action the engine asked for. `state` is the one it left, `run` the
/// run before it.
fn save_action(
    tx: &WorkflowTx<'_>,
    run_id: &str,
    seq: i64,
    state: &RunState,
    run: &LoadedRun,
    action: &Action,
) -> Stored {
    let kind = kind_of(&action.kind);
    let id = (action.id.as_str(), action.step.as_str(), kind);
    tx.insert_action(run_id, seq, id, &encode(action)?)?;
    match &action.kind {
        ActionKind::RunAgent { agent, access, .. } => {
            // Everything that limits the agent reads this copy: its sends, its
            // session's ceiling and the workspace's turn.
            let copy = bot_config(&run.bots, &action.step, agent)?;
            let config = match run.origin {
                Some(_) => encode(&access::limited(*access, copy))?,
                None => encode(copy)?,
            };
            let row = NewAgentRow {
                action_id: &action.id,
                step: &action.step,
                visit: state.visit,
                attempt: work(state, &action.id).map_or(1, |w| w.attempt),
                bot: agent,
                bot_config: &config,
                commit: action.commit.as_deref(),
            };
            tx.insert_agent(run_id, &row)?;
        }
        ActionKind::Cancel { target } => {
            // It may be closed already: the commit moved under the very result
            // that reported it.
            tx.settle_action(run_id, target, "cancelled", None)?;
            let end = AgentEnd {
                status: WorkflowAgentStatus::Cancelled,
                outcome: None,
                commit: None,
                report: None,
                error: None,
            };
            tx.settle_agent(run_id, target, &end)?;
        }
        _ => {}
    }
    Ok(())
}

/// One start of the app: who holds a claim. Make one at launch and keep it.
///
/// Stored as `pid/launch/start`. Earlier versions wrote `pid/launch`, and read
/// the new form as such a claim with a longer `launch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimOwner {
    pid: u32,
    launch: String,
    /// [`crate::process_tree::start_id`] of the process, if it could be read.
    started: Option<String>,
}

/// This process's own, read once: every claim it writes has the same.
fn own_start() -> Option<&'static str> {
    static OWN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let own = OWN.get_or_init(|| crate::process_tree::start_id(std::process::id()));
    own.as_deref()
}

/// Whether `pid` is a running Claudette. After a restart of the machine
/// another program may have the id, so the name counts. When the name cannot
/// be read, any running process counts: a claim taken from a Claudette that
/// still works on it would run the work twice.
fn claudette_is_running(pid: u32) -> bool {
    match crate::process_tree::process_name(pid) {
        Ok(name) => name.is_some_and(|n| n.to_ascii_lowercase().contains("claudette")),
        Err(_) => crate::child_run::liveness::pid_is_alive(pid),
    }
}

impl ClaimOwner {
    pub fn new() -> Self {
        Self {
            pid: std::process::id(),
            launch: uuid::Uuid::new_v4().to_string(),
            started: own_start().map(str::to_string),
        }
    }

    /// An owner in another process.
    #[cfg(test)]
    pub(super) fn for_test(pid: u32) -> Self {
        Self {
            pid,
            started: None,
            ..Self::new()
        }
    }

    /// Whether the process that made this claim still runs. Another one that
    /// got its id does not count, where the start is known on both sides. If
    /// it is not, the claim stands: two processes must never do one work.
    pub(super) fn is_running(&self) -> bool {
        if self.pid == std::process::id() {
            // This process writes the same start into all of its claims.
            return self.started.as_deref() == own_start();
        }
        claudette_is_running(self.pid)
            && !self.is_reused(crate::process_tree::start_id(self.pid).as_deref())
    }

    /// Whether the process that has the id now, which started at `now`, is
    /// surely another one.
    fn is_reused(&self, now: Option<&str>) -> bool {
        matches!((self.started.as_deref(), now), (Some(then), Some(now)) if then != now)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        let (pid, launch) = text.split_once('/')?;
        let (launch, started) = match launch.split_once('/') {
            Some((launch, started)) => (launch, Some(started.to_string())),
            None => (launch, None),
        };
        Some(Self {
            pid: pid.parse().ok()?,
            launch: launch.to_string(),
            started,
        })
    }
}

impl Default for ClaimOwner {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ClaimOwner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.pid, self.launch)?;
        match &self.started {
            Some(started) => write!(f, "/{started}"),
            None => Ok(()),
        }
    }
}

/// A run's actions nobody has claimed, in the order to carry them out.
pub fn pending_actions(db: &Database, run_id: &str) -> Stored<Vec<Action>> {
    let rows = db.pending_workflow_actions(run_id)?;
    rows.iter()
        .map(|(run, _, json)| read_action(db, run, json))
        .collect()
}

/// An action that is not closed, of any run.
#[derive(Debug)]
pub struct OpenAction {
    pub run_id: String,
    pub action_id: String,
    /// An error when it could not be read; its run has then ended.
    pub action: Stored<Action>,
    pub claimed: bool,
    /// Whose work it is: who claimed it or, for a `cancel`, who claimed the
    /// action it cancels. `None` when nobody did.
    pub holder: Option<ClaimOwner>,
}

/// Every open action of every run, in the order to carry them out: `pending`
/// ones, and `claimed` ones whoever holds them. A `cancel` stays open after its
/// run ends, so this is how one is found after a restart.
pub fn open_actions(db: &Database) -> Stored<Vec<OpenAction>> {
    let rows = db.open_workflow_actions()?;
    let open = rows.into_iter().map(|row| {
        let (run_id, action_id, json) = row.action;
        let holder = row.claimed_by.or(row.target_claimed_by);
        OpenAction {
            action: read_action(db, &run_id, &json),
            run_id,
            action_id,
            claimed: row.claimed,
            holder: holder.as_deref().and_then(ClaimOwner::parse),
        }
    });
    Ok(open.collect())
}

/// Take an action to carry it out. Of all callers, one gets it; `None` for the
/// rest, and for an action that was withdrawn or closed.
pub fn claim_action(
    db: &Database,
    run_id: &str,
    action_id: &str,
    owner: &ClaimOwner,
) -> Stored<Option<Action>> {
    let tx = db.workflow_tx()?;
    let Some(json) = tx.claim_action(run_id, action_id, &owner.to_string())? else {
        return Ok(None);
    };
    match decode("action", &json) {
        Ok(action) => {
            tx.commit()?;
            Ok(Some(action))
        }
        Err(e) => {
            // Give the claim up before the run ends.
            drop(tx);
            end_with(db.workflow_tx()?, run_id, &e)?;
            Err(e)
        }
    }
}

/// Record the chat session that `owner`'s claimed agent works in, and when its
/// time is up (RFC 3339). Do it before sending the first message, so that a
/// crash cannot hide that the agent may be at work. False when the claim is no
/// longer `owner`'s, or the agent is over: then send nothing.
pub fn set_agent_session(
    db: &Database,
    run_id: &str,
    action_id: &str,
    owner: &ClaimOwner,
    chat_session_id: &str,
    deadline: Option<&str>,
) -> Stored<bool> {
    let owner = owner.to_string();
    Ok(db.set_workflow_agent_session(run_id, action_id, &owner, chat_session_id, deadline)?)
}

/// Close a claimed `cancel` action that was carried out. False for any other
/// kind, or when the claim is not `owner`'s.
pub fn finish_cancel(
    db: &Database,
    run_id: &str,
    action_id: &str,
    owner: &ClaimOwner,
) -> Stored<bool> {
    Ok(db.finish_workflow_cancel(run_id, action_id, &owner.to_string())?)
}

/// An action whose claim passed to the caller of [`recover_claims`].
#[derive(Debug)]
pub struct Recovered {
    pub run_id: String,
    pub action_id: String,
    /// An error when it could not be read; its run has then ended.
    pub action: Stored<Action>,
}

/// Take over the claims of every owner whose process is gone. Each claim goes
/// to one caller only, however many start at once. The work may already have
/// begun: see the module's documentation.
///
/// `is_alive` says whether the owner's process still runs
/// ([`ClaimOwner::is_running`]).
///
/// On an error no claim has moved, so calling again finds them all.
pub fn recover_claims(
    db: &Database,
    me: &ClaimOwner,
    is_alive: impl Fn(&ClaimOwner) -> bool,
) -> Stored<Vec<Recovered>> {
    let mut dead = Vec::new();
    for name in db.workflow_claim_owners()? {
        let Some(owner) = ClaimOwner::parse(&name) else {
            tracing::warn!(
                target: "claudette::workflow",
                owner = %name,
                "leaving workflow claims of an owner this version cannot check"
            );
            continue;
        };
        // An earlier start with this process's own id is gone too.
        if owner != *me && (owner.pid == me.pid || !is_alive(&owner)) {
            dead.push(name);
        }
    }
    if dead.is_empty() {
        return Ok(Vec::new());
    }
    // All or none: a claim moved before an error would be the caller's without
    // the caller knowing, and nobody would look for it again.
    let tx = db.workflow_tx()?;
    let mut claims = Vec::new();
    for name in &dead {
        claims.extend(tx.move_claims(name, &me.to_string())?);
    }
    tx.commit()?;
    // From here on an error belongs to one action, and is returned with it.
    let recovered = claims
        .into_iter()
        .map(|(run_id, action_id, json)| Recovered {
            action: read_action(db, &run_id, &json),
            run_id,
            action_id,
        });
    Ok(recovered.collect())
}

/// The events that changed a run, in order.
pub fn events(db: &Database, run_id: &str) -> Stored<Vec<Event>> {
    let rows = db.workflow_event_rows(run_id)?;
    rows.iter().map(|json| decode("event", json)).collect()
}

// ----- helpers -----

/// Read an action. If that fails, its run ends.
fn read_action(db: &Database, run_id: &str, json: &StoredText) -> Stored<Action> {
    let action = decode("action", json);
    if let Err(e) = &action {
        end_with(db.workflow_tx()?, run_id, e)?;
    }
    action
}

/// End a run that `error` says cannot go on.
fn end_with(tx: WorkflowTx<'_>, run_id: &str, error: &StoreError) -> Stored {
    tracing::error!(
        target: "claudette::workflow",
        run_id,
        code = error.code(),
        "workflow run cannot go on"
    );
    tx.fail_run(run_id, error.code(), &error.to_string())?;
    Ok(tx.commit()?)
}

fn read_run(run: &StoredRun) -> Stored<LoadedRun> {
    let definition = run.definition.as_ref();
    let definition = definition.map_err(|e| unreadable("definition", e))?;
    let workflow = Workflow::parse(definition).map_err(StoreError::Definition)?;
    let bots = decode("bots", &run.bots)?;
    let origin = read_origin(run)?;
    let state = read_state(run)?;
    if let Some(step) = state.step()
        && !workflow.definition().steps.contains_key(step)
    {
        return Err(no_such_step(step));
    }
    if state.is_over() && !run.over {
        return Err(StoreError::Inconsistent {
            message: "its state is over, but the run is not".into(),
        });
    }
    Ok(LoadedRun {
        workflow,
        bots,
        state,
        origin,
    })
}

/// What cannot be read ends the run: as one of bots, its steps would no longer
/// limit them.
fn read_origin(run: &StoredRun) -> Stored<Option<WorkflowOrigin>> {
    let Some(extra) = &run.extra else {
        return Ok(None);
    };
    let extra = extra.as_ref().map_err(|e| unreadable("origin", e))?;
    let extra: RunExtra = serde_json::from_str(extra).map_err(|e| unreadable("origin", e))?;
    Ok(extra.workflow)
}

fn read_state(run: &StoredRun) -> Stored<RunState> {
    if run.state_version != Some(STATE_VERSION) {
        let found = match run.state_version {
            Some(version) => version.to_string(),
            None => "none".into(),
        };
        let message = format!("version {found}; this app reads version {STATE_VERSION}");
        return Err(unreadable("state", message));
    }
    decode("state", &run.state)
}

/// A failure here says nothing about what is stored, so it does not end the run.
fn encode<T: Serialize + ?Sized>(value: &T) -> Stored<String> {
    serde_json::to_string(value)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)).into())
}

/// Read a stored value, refusing one that would lose or gain anything. serde
/// alone reads a missing answer as "no answer" and skips a field it does not
/// know, such as one a newer version uses to say an answer has ended.
fn decode<T: Serialize + DeserializeOwned>(what: &'static str, text: &StoredText) -> Stored<T> {
    let text = text.as_ref().map_err(|e| unreadable(what, e))?;
    let stored: Value = serde_json::from_str(text).map_err(|e| unreadable(what, e))?;
    let value: T = serde_json::from_value(stored.clone()).map_err(|e| unreadable(what, e))?;
    let read = serde_json::to_value(&value).map_err(|e| unreadable(what, e))?;
    if read == stored {
        Ok(value)
    } else {
        Err(unreadable(what, "it has missing or unknown fields"))
    }
}

fn unreadable(what: &'static str, message: impl ToString) -> StoreError {
    StoreError::Unreadable {
        what,
        message: message.to_string(),
    }
}

fn no_such_run(run_id: &str) -> StoreError {
    StoreError::NoSuchRun { run: run_id.into() }
}

fn no_such_step(step: &str) -> StoreError {
    StoreError::Inconsistent {
        message: format!("its state names the step `{step}`, which its workflow lacks"),
    }
}

/// The copy of the bot a step calls `name`. Handles do not differ by case, so
/// the copy may be kept under another spelling, such as a repository's own.
pub(super) fn copy_of<'b>(bots: &'b Bots, name: &str) -> Option<&'b Value> {
    let same = || {
        bots.iter()
            .find(|(key, _)| handle_key(key) == handle_key(name))
    };
    bots.get(name).or_else(|| Some(same()?.1))
}

fn bot_config<'b>(bots: &'b Bots, step: &str, bot: &str) -> Stored<&'b Value> {
    copy_of(bots, bot).ok_or_else(|| StoreError::MissingBot {
        step: step.into(),
        bot: bot.into(),
    })
}

fn status_of(state: &RunState) -> WorkflowRunStatus {
    match state.position {
        Position::NotStarted => WorkflowRunStatus::Pending,
        Position::Choosing { .. } | Position::Working { .. } => WorkflowRunStatus::Running,
        Position::Gate { .. } | Position::AskOwner { .. } => WorkflowRunStatus::NeedsOwner,
        Position::Ended { .. } => WorkflowRunStatus::Done,
        Position::Stopped { .. } => WorkflowRunStatus::Stopped,
    }
}

/// The name serde gives the kind. The migration's triggers rely on `cancel`.
fn kind_of(kind: &ActionKind) -> &'static str {
    match kind {
        ActionKind::RunAgent { .. } => "run_agent",
        ActionKind::ChooseAgents { .. } => "choose_agents",
        ActionKind::RunCommand { .. } => "run_command",
        ActionKind::RunScm { .. } => "run_scm",
        ActionKind::AskOwner { .. } => "ask_owner",
        ActionKind::Cancel { .. } => "cancel",
    }
}

fn work<'s>(state: &'s RunState, action: &str) -> Option<&'s Work> {
    match &state.position {
        Position::Working { work, .. } => work.iter().find(|w| w.action == action),
        _ => None,
    }
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[test]
    fn a_claim_names_the_start_of_its_process() {
        let me = ClaimOwner::new();
        assert!(me.started.is_some());
        assert_eq!(ClaimOwner::parse(&me.to_string()), Some(me.clone()));
        assert!(me.is_running());
        assert!(
            ClaimOwner::new().is_running(),
            "another one of this process"
        );

        // An earlier process had this id: with its own start, or from a
        // version that wrote none.
        for text in [format!("{}/launch/1", me.pid), format!("{}/launch", me.pid)] {
            let before = ClaimOwner::parse(&text).unwrap();
            assert_eq!(before.to_string(), text);
            assert!(!before.is_running(), "{text}");
        }
    }

    /// Only two known starts that differ take a claim away.
    #[test]
    fn an_unknown_start_never_takes_a_claim() {
        let old = ClaimOwner::parse("7/launch").unwrap();
        assert_eq!((old.pid, old.launch.as_str()), (7, "launch"));
        let new = ClaimOwner::parse("7/launch/55").unwrap();
        assert_eq!(new.launch, "launch");
        assert!(!old.is_reused(Some("55")) && !old.is_reused(None));
        assert!(!new.is_reused(Some("55")) && !new.is_reused(None));
        assert!(new.is_reused(Some("56")));
    }
}
