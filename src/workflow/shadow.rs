//! Runs each factory task through the workflow engine beside
//! `plan_next_actions`, and logs where the two would do something else. It
//! decides nothing: the factory goes on as planned whatever is found here.
//!
//! - **Read-only.** SQLite itself refuses a write while a comparison runs.
//! - **It cannot fail a factory.** Errors and panics end in a log line.
//! - **Cheap.** The supervisor plans on every tick, so a factory is compared
//!   again only after something happened in it.
//! - **Quiet.** A difference is logged once, as ids and fixed words. No text
//!   an agent or a person wrote is ever part of one.
//!
//! Only a task's own moves are compared ([`Move`]). Dispatching the backlog,
//! worker slots, hot-file leases, budget holds and a busy lead stay with the
//! factory, so a task they hold back is left out. Neither planner reads git: a
//! commit that moved after its review is the executor's to find.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{LazyLock, Mutex};

use super::Workflow;
use super::factory_pipeline::{
    Happened, Head, Loop, Pipeline, Reason, Refused, Review, Standing, Waits, replay,
};
use super::format::outcome;
use crate::db::Database;
use crate::factory::approval::{self, RoundState, TaskApproval};
use crate::factory::leases::hot_file_resource;
use crate::factory::owner_review::OWNER_CHANGES_REQUESTED;
use crate::factory::review_merge::GroupIndex;
use crate::factory::review_rounds::{self as rounds, RoundView, TaskLoop};
use crate::factory::state_machine::{
    AdvancePlan, NextAction, TASK_READY_TO_INTEGRATE, plan_next_actions, resolve_review_role,
};
use crate::factory::{FactoryError, budget_hold, lead_hold, parse_time, runs};
use crate::model::factory_review_loop::{LoopReason, LoopStep, LoopThen};
use crate::model::{
    DeliveryMode, Factory, FactoryEvent, FactoryRun, FactoryStatus, FactoryTask, LeaseKind,
    ReviewVerdict, ReviewerReport, RoleKind, RunStatus, TaskRisk, TaskStage, WorkerReport,
    WorkerReportStatus,
};

/// A task's next move, by either planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Move {
    /// Nothing without the lead or the owner.
    Wait,
    StartReview,
    /// Queued for a worker slot counts as started.
    StartFix,
    /// On to approval, the review done.
    Advance,
    /// To `done`, the owner having approved.
    Finish,
}

impl Move {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wait => "wait",
            Self::StartReview => "start_review",
            Self::StartFix => "start_fix",
            Self::Advance => "advance",
            Self::Finish => "finish",
        }
    }
}

/// A task the two planners disagree about. Ids and fixed words only.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Difference {
    pub factory_id: String,
    pub task_id: String,
    /// What the factory does.
    pub factory: Move,
    /// What the engine would do.
    pub engine: Move,
    pub reason: Reason,
}

/// Compare `plan`, which `plan_next_actions` just made from `db`, with the
/// engine, and log what is new. `lead_busy` and `case_insensitive_paths` are
/// what `plan` was made with. Never panics, and never changes anything.
pub fn observe(
    db: &Database,
    factory_id: &str,
    lead_busy: bool,
    case_insensitive_paths: bool,
    plan: &AdvancePlan,
) {
    static SEEN: LazyLock<Shadow> = LazyLock::new(Shadow::default);
    SEEN.observe(db, factory_id, lead_busy, case_insensitive_paths, plan);
}

/// Why a comparison gave no answer. Never the error's own text, which may
/// quote a stored value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    Error(&'static str),
    Panicked,
}

impl From<FactoryError> for Failure {
    fn from(e: FactoryError) -> Self {
        Self::Error(e.code())
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        FactoryError::from(e).into()
    }
}

impl From<Refused> for Failure {
    fn from(_: Refused) -> Self {
        Self::Error("replay_refused")
    }
}

/// The most differences and factories remembered. The oldest is forgotten
/// first, and might then be logged once more.
const MAX_DIFFERENCES: usize = 1_000;
const MAX_FACTORIES: usize = 200;

/// What was compared and logged already.
#[derive(Default)]
struct Shadow {
    /// Held only to look something up, never while comparing.
    seen: Mutex<Seen>,
}

#[derive(Default)]
struct Seen {
    differences: Recent<Difference>,
    /// Each factory with [`fingerprint`] of its last comparison.
    compared: Recent<(String, u64)>,
}

/// A set that forgets its oldest entry when full.
struct Recent<T> {
    set: HashSet<T>,
    order: VecDeque<T>,
}

impl<T> Default for Recent<T> {
    fn default() -> Self {
        Self {
            set: HashSet::new(),
            order: VecDeque::new(),
        }
    }
}

impl<T: Clone + Eq + Hash> Recent<T> {
    /// Whether `item` was not in the set.
    fn insert(&mut self, item: &T, max: usize) -> bool {
        if !self.set.insert(item.clone()) {
            return false;
        }
        self.order.push_back(item.clone());
        if self.order.len() > max
            && let Some(oldest) = self.order.pop_front()
        {
            self.set.remove(&oldest);
        }
        true
    }

    fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        self.set.retain(&keep);
        self.order.retain(&keep);
    }
}

impl Shadow {
    fn observe(
        &self,
        db: &Database,
        factory_id: &str,
        lead_busy: bool,
        case_insensitive_paths: bool,
        plan: &AdvancePlan,
    ) {
        match self.compare(db, factory_id, lead_busy, case_insensitive_paths, plan) {
            Ok(new) => new.iter().for_each(log),
            Err(failure) => log_failure(factory_id, failure),
        }
    }

    /// The differences not returned before.
    fn compare(
        &self,
        db: &Database,
        factory_id: &str,
        lead_busy: bool,
        case_insensitive_paths: bool,
        plan: &AdvancePlan,
    ) -> Result<Vec<Difference>, Failure> {
        let found = guarded(db, |db| {
            let Some(factory) = db.get_factory(factory_id)? else {
                return Ok(Vec::new());
            };
            // Noted before comparing, so that a comparison that fails is not
            // tried, and logged, again on every tick.
            if !self.changed(factory_id, fingerprint(db, &factory, lead_busy, plan)?) {
                return Ok(Vec::new());
            }
            let found = differences(db, &factory, lead_busy, plan)?;
            if found.is_empty() {
                return Ok(found);
            }
            // Something may have happened since `plan` was made. Only what a
            // plan made from this same snapshot disagrees with counts.
            let plan = plan_next_actions(db, factory_id, lead_busy, case_insensitive_paths)?;
            differences(db, &factory, lead_busy, &plan)
        })?;
        Ok(found.into_iter().filter(|d| self.is_new(d)).collect())
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn is_new(&self, difference: &Difference) -> bool {
        let mut seen = self.seen();
        seen.differences.insert(difference, MAX_DIFFERENCES)
    }

    fn changed(&self, factory_id: &str, fingerprint: u64) -> bool {
        let entry = (factory_id.to_string(), fingerprint);
        let mut seen = self.seen();
        if seen.compared.set.contains(&entry) {
            return false;
        }
        seen.compared.retain(|(id, _)| id != factory_id);
        seen.compared.insert(&entry, MAX_FACTORIES)
    }
}

fn log(d: &Difference) {
    tracing::info!(
        target: "claudette::workflow",
        factory_id = %d.factory_id,
        task_id = %d.task_id,
        factory = d.factory.as_str(),
        engine = d.engine.as_str(),
        reason = d.reason.as_str(),
        "the workflow engine would handle a factory task differently"
    );
}

fn log_failure(factory_id: &str, failure: Failure) {
    let error = match failure {
        Failure::Error(code) => code,
        Failure::Panicked => "panicked",
    };
    tracing::warn!(
        target: "claudette::workflow",
        factory_id = %factory_id,
        error,
        "could not compare a factory with the workflow engine"
    );
}

/// Run `compare` on one snapshot of `db`, with writes refused by SQLite and
/// panics caught.
fn guarded<T>(
    db: &Database,
    compare: impl FnOnce(&Database) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let run = || db.read_only(compare)?;
    catch_unwind(AssertUnwindSafe(run)).unwrap_or(Err(Failure::Panicked))
}

/// Changes whenever a factory may compare differently: its settings, its
/// event log (every settled run, round, answer and stage change writes there),
/// its tasks (editing one writes no event) or the plan.
fn fingerprint(
    db: &Database,
    factory: &Factory,
    lead_busy: bool,
    plan: &AdvancePlan,
) -> Result<u64, Failure> {
    let last_event = db.last_factory_event_id(&factory.id)?;
    let mut hasher = DefaultHasher::new();
    (last_event, lead_busy, format!("{factory:?}")).hash(&mut hasher);
    for task in compared_tasks(db, &factory.id)? {
        (&task.id, &task.workspace_id, &task.hot_files).hash(&mut hasher);
        (task.stage.as_str(), task.risk.as_str(), &task.review_role).hash(&mut hasher);
    }
    let mut moves: Vec<_> = planned_moves(plan).into_iter().collect();
    moves.sort_unstable_by_key(|(task, _)| *task);
    moves.hash(&mut hasher);
    Ok(hasher.finish())
}

/// The factory's move for each task in its plan. Backlog dispatch is not one.
fn planned_moves(plan: &AdvancePlan) -> HashMap<&str, Move> {
    let started = plan.actions.iter().filter_map(|action| match action {
        NextAction::SpawnReview { task_id, .. } => Some((task_id.as_str(), Move::StartReview)),
        NextAction::SpawnFix { task_id, .. } => Some((task_id.as_str(), Move::StartFix)),
        NextAction::AdvanceApproved { task_id, .. } => Some((task_id.as_str(), Move::Advance)),
        NextAction::FinishOwnerApproved { task_id, .. } => Some((task_id.as_str(), Move::Finish)),
        NextAction::DispatchBacklog { .. } => None,
    });
    // Only fixes are ever queued.
    let queued = plan.deferred_suppressions.iter();
    let queued = queued.map(|d| (d.task_id.as_str(), Move::StartFix));
    started.chain(queued).collect()
}

/// What the comparison reads, once for all tasks.
struct Facts {
    runs: Vec<FactoryRun>,
    loops: HashMap<String, TaskLoop>,
    groups: GroupIndex,
    approvals: HashMap<String, RoundState>,
    /// The owner's change requests, and the notes handing a task to the lead.
    notes: Vec<FactoryEvent>,
}

impl Facts {
    fn read(db: &Database, factory: &Factory, tasks: &[FactoryTask]) -> Result<Self, Failure> {
        let open = db.list_open_factory_owner_actions(&factory.id)?;
        Ok(Self {
            runs: db.list_factory_runs(&factory.id)?,
            loops: rounds::factory_loops(db, &factory.recipe, tasks, &open)?,
            groups: GroupIndex::load(db, &factory.id)?,
            approvals: approval::round_states(db, &factory.id)?,
            notes: db.list_factory_notes_any(
                &factory.id,
                &[OWNER_CHANGES_REQUESTED, TASK_READY_TO_INTEGRATE],
            )?,
        })
    }

    fn notes_of<'a>(
        &'a self,
        task: &'a FactoryTask,
        key: &'a str,
    ) -> impl Iterator<Item = &'a FactoryEvent> {
        self.notes.iter().filter(move |note| {
            let event = note.data.as_ref().and_then(|d| d.get("event"));
            note.task_id.as_deref() == Some(&task.id) && event.and_then(|e| e.as_str()) == Some(key)
        })
    }
}

/// The tasks that may have a move of their own.
fn compared_tasks(db: &Database, factory_id: &str) -> Result<Vec<FactoryTask>, Failure> {
    let mut tasks = db.list_factory_tasks(factory_id)?;
    tasks.retain(|t| {
        !matches!(t.stage, TaskStage::Backlog | TaskStage::Done)
            && t.blocked_reason.is_none()
            && t.workspace_id.is_some()
    });
    Ok(tasks)
}

fn differences(
    db: &Database,
    factory: &Factory,
    lead_busy: bool,
    plan: &AdvancePlan,
) -> Result<Vec<Difference>, Failure> {
    if factory.status != FactoryStatus::Active || lead_hold::wakes_held(db, &factory.id)? {
        return Ok(Vec::new());
    }
    let tasks = compared_tasks(db, &factory.id)?;
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    let spend = runs::can_spawn(db, &factory.id)?;
    if budget_hold::holds(factory, &spend).is_some() {
        return Ok(Vec::new());
    }
    let facts = Facts::read(db, factory, &tasks)?;
    let planned = planned_moves(plan);
    let mut workflows: BTreeMap<Pipeline, Workflow> = BTreeMap::new();
    let mut found = Vec::new();
    for task in &tasks {
        let Some(state) = facts.loops.get(&task.id) else {
            continue;
        };
        if is_out(&facts, task, state) {
            continue;
        }
        let approval = facts.approvals.get(&task.id);
        let approval = approval.map_or(TaskApproval::NotRequested, RoundState::approval);
        let auto = factory.permissions.auto_approve_tasks;
        // The factory takes up an auto-approval that was cut short only while
        // the lead is idle.
        if lead_busy
            && auto
            && task.stage == TaskStage::AwaitingApproval
            && approval == TaskApproval::NotRequested
        {
            continue;
        }
        let latest = state.latest();
        let prior_role = latest.map(|r| r.opened.role_id.as_str());
        if resolve_review_role(&factory.recipe, task, prior_role).is_none() {
            // A recipe with no reviewer has no pipeline to compare.
            continue;
        }

        let pipeline = pipeline(factory, task, state);
        let workflow = match workflows.get(&pipeline) {
            Some(workflow) => workflow,
            None => {
                let made = pipeline.workflow();
                let made = made.map_err(|_| Failure::Error("invalid_definition"))?;
                workflows.entry(pipeline).or_insert(made)
            }
        };
        let history = history(&facts, task, state, &approval);
        let standing = replay(workflow, &history)?;

        let reviewed = latest.and_then(|r| r.resolved_event_id).unwrap_or(0);
        let handed_over = facts
            .notes_of(task, TASK_READY_TO_INTEGRATE)
            .any(|note| note.id > reviewed);
        let engine = match standing.waits {
            Waits::ForReview => Move::StartReview,
            Waits::ForFix => Move::StartFix,
            Waits::ForApproval if task.stage != TaskStage::AwaitingApproval => Move::Advance,
            // The stage moved, and nobody was told.
            Waits::ForApproval
                if auto && approval == TaskApproval::NotRequested && !handed_over =>
            {
                Move::Advance
            }
            Waits::Finished => Move::Finish,
            Waits::ForApproval | Waits::ForSomeone => Move::Wait,
        };
        let factory_move = planned.get(task.id.as_str()).copied().unwrap_or(Move::Wait);
        if engine == factory_move {
            continue;
        }
        if (factory_move, engine) == (Move::Wait, Move::StartFix)
            && fix_may_be_queued(db, factory, task, &tasks, plan, spend.capacity_left)?
        {
            continue;
        }
        found.push(Difference {
            factory_id: factory.id.clone(),
            task_id: task.id.clone(),
            factory: factory_move,
            engine,
            reason: explain(&standing, task, state, &history, factory_move, engine),
        });
    }
    Ok(found)
}

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

/// A run, a review round or a merge is still out, so nobody has a move.
fn is_out(facts: &Facts, task: &FactoryTask, state: &TaskLoop) -> bool {
    let id = Some(task.id.as_str());
    let mut runs = facts.runs.iter().filter(|r| r.task_id.as_deref() == id);
    let mut groups = facts.groups.groups.iter();
    runs.any(is_unsettled)
        || state.latest().is_some_and(|r| r.resolved.is_none())
        || groups.any(|g| g.task_id.as_deref() == id && !facts.groups.is_resolved(&g.group_id))
}

fn pipeline(factory: &Factory, task: &FactoryTask, state: &TaskLoop) -> Pipeline {
    let review_loop = state.review_loop.as_ref().map(|l| Loop {
        auto_rounds: l.auto_rounds,
        then_continue: l.then == LoopThen::Continue,
    });
    Pipeline {
        review_loop,
        review_fixes: factory.permissions.auto_approve_tasks || task.risk == TaskRisk::Risky,
        lead_merges: factory.delivery_mode == DeliveryMode::IntegrationBranch
            || factory.permissions.merge_after_approval,
    }
}

/// The planner says nothing about a fix it queued before, once the events
/// that led to it are handled. So with no slot or a hot file taken, silence
/// may mean a queued fix.
fn fix_may_be_queued(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
    tasks: &[FactoryTask],
    plan: &AdvancePlan,
    slots: i64,
) -> Result<bool, Failure> {
    let fixes = plan.actions.iter().filter_map(|a| match a {
        NextAction::SpawnFix { task_id, .. } => Some(task_id.as_str()),
        _ => None,
    });
    let fixes: HashSet<&str> = fixes.collect();
    if slots <= i64::try_from(fixes.len()).unwrap_or(i64::MAX) {
        return Ok(true);
    }
    // Compared without case: a false match only leaves the task out for now.
    let keys = |task: &FactoryTask| -> Result<HashSet<String>, FactoryError> {
        let files = task.hot_files.iter();
        files
            .map(|file| hot_file_resource(&factory.repository_id, file, true))
            .map(|key| Ok(key?.to_lowercase()))
            .collect()
    };
    let mut held: HashSet<String> = HashSet::new();
    for lease in db.list_factory_leases(&factory.id)? {
        if lease.kind == LeaseKind::HotFile {
            held.insert(lease.resource.to_lowercase());
        }
    }
    for other in tasks.iter().filter(|t| fixes.contains(t.id.as_str())) {
        held.extend(keys(other)?);
    }
    Ok(!keys(task)?.is_disjoint(&held))
}

fn explain(
    standing: &Standing,
    task: &FactoryTask,
    state: &TaskLoop,
    history: &[Happened],
    factory: Move,
    engine: Move,
) -> Reason {
    let fixed = || {
        let worked = |h: &&Happened| matches!(h, Happened::Worked { .. });
        history.iter().filter(worked).count() > 1
    };
    let approving = matches!(factory, Move::Advance | Move::Finish)
        || task.stage == TaskStage::AwaitingApproval;
    // These two say what someone did, not that the review is missing.
    let missing_review_first = [Reason::OutsidePipeline, Reason::ChangeRequest];
    match standing.doubt {
        Some(reason) if !missing_review_first.contains(&reason) => reason,
        _ if engine == Move::StartReview && approving => Reason::NotReviewed,
        Some(reason) => reason,
        None if (factory, engine) == (Move::Wait, Move::StartFix) && !state.is_on() && fixed() => {
            Reason::FixAlreadyUsed
        }
        // Moved back by hand.
        None if engine == Move::Advance && task.stage == TaskStage::InFlight => {
            Reason::OutsidePipeline
        }
        None => Reason::Unexplained,
    }
}

// ----- a task's history -----

/// What happened to `task` in its current workspace, from settled runs only.
/// Runs from before a restart belong to another workspace.
fn history(
    facts: &Facts,
    task: &FactoryTask,
    state: &TaskLoop,
    approval: &TaskApproval,
) -> Vec<Happened> {
    let runs: Vec<&FactoryRun> = facts
        .runs
        .iter()
        .filter(|r| r.task_id.as_deref() == Some(&task.id) && r.workspace_id == task.workspace_id)
        .collect();
    let round_of = |run: &FactoryRun| {
        let mut rounds = state.rounds.iter();
        rounds.position(|r| r.opened.members.contains(&run.id))
    };
    // Those from before a restart come before every run here, where the replay
    // has no use for them.
    let mut requests = facts
        .notes_of(task, OWNER_CHANGES_REQUESTED)
        .map(|note| parse_time(&note.created_at))
        .peekable();

    let mut history = Vec::new();
    let mut told = HashSet::new();
    let mut unrecorded: Vec<&FactoryRun> = Vec::new();
    for (i, run) in runs.iter().enumerate() {
        let works = matches!(run.role_kind, RoleKind::Implement | RoleKind::Fix);
        let round = round_of(run);
        if (works || round.is_some()) && !unrecorded.is_empty() {
            history.push(Happened::Reviewed(unrecorded_review(facts, &unrecorded)));
            unrecorded.clear();
        }
        let planned = parse_time(&run.created_at);
        while requests.next_if(|asked| *asked <= planned).is_some() {
            history.push(Happened::ChangesRequested);
        }
        if works {
            // The next review, if it is the next thing, knows the commit.
            let next = runs.get(i + 1).and_then(|next| round_of(next));
            let head = next.and_then(|r| state.rounds[r].opened.head_sha.clone());
            history.push(Happened::Worked {
                outcome: worker_outcome(run),
                commit: head.unwrap_or_else(|| format!("work:{}", run.id)),
            });
        } else if let Some(index) = round {
            if told.insert(index) {
                let round = &state.rounds[index];
                history.push(Happened::Reviewed(recorded_review(
                    facts,
                    round,
                    state.is_on(),
                )));
            }
        } else if run.role_kind == RoleKind::Review
            // A recorded round already has its merge run's result.
            || (run.role_kind == RoleKind::MergeReview
                && !matches!(history.last(), Some(Happened::Reviewed(_))))
        {
            unrecorded.push(run);
        }
    }
    if !unrecorded.is_empty() {
        history.push(Happened::Reviewed(unrecorded_review(facts, &unrecorded)));
    }
    history.extend(requests.map(|_| Happened::ChangesRequested));
    if task.stage == TaskStage::AwaitingApproval && *approval == TaskApproval::Approved {
        history.push(Happened::Approved);
    }
    history
}

fn report<T: serde::de::DeserializeOwned>(run: &FactoryRun) -> Option<T> {
    if run.status != RunStatus::Completed {
        return None;
    }
    serde_json::from_value(run.report.clone()?).ok()
}

fn worker_outcome(run: &FactoryRun) -> Option<&'static str> {
    Some(match report::<WorkerReport>(run)?.status {
        WorkerReportStatus::Completed => outcome::COMPLETED,
        WorkerReportStatus::Blocked => outcome::BLOCKED,
        WorkerReportStatus::NeedsDecision => outcome::NEEDS_DECISION,
    })
}

/// What a review's report says, as the factory reads it without a loop.
/// Changes requested and none named is `None`: the lead has to read it.
fn review_outcome(report: &ReviewerReport) -> Option<&'static str> {
    match report.verdict {
        _ if !report.blocking.is_empty() => Some(outcome::BLOCKING),
        ReviewVerdict::Approve => Some(outcome::CLEAN),
        _ => None,
    }
}

/// What the round's merge run reported, if it had one. `Some(None)` when that
/// run gave no report.
fn merge_report(facts: &Facts, round: &RoundView) -> Option<Option<ReviewerReport>> {
    let note = facts.groups.merging.get(round.opened.group_id.as_ref()?)?;
    let id = note.get("merge_run_id").and_then(|id| id.as_str());
    let run = facts.runs.iter().find(|r| Some(r.id.as_str()) == id);
    Some(run.and_then(report))
}

/// `loop_on`: a loop governs the task now.
fn recorded_review(facts: &Facts, round: &RoundView, loop_on: bool) -> Review {
    let mut review = Review {
        head: round
            .opened
            .head_sha
            .clone()
            .map_or(Head::Unreadable, Head::At),
        outcome: None,
        growth_stop: false,
        split: false,
        answer: round.answer,
    };
    let Some(resolved) = round.resolved.as_ref() else {
        return review;
    };
    let record = &resolved.record;
    if resolved.abandoned || !record.counts {
        return review;
    }
    let by_loop = loop_on && resolved.loop_on;
    let blocking = if by_loop {
        resolved.open_blocking
    } else {
        record.merged.blocking
    };
    let verdicts = || record.reviewers.iter().filter_map(|r| r.verdict);
    let approves = |v| v == ReviewVerdict::Approve;
    let merged = resolved
        .result_run_id
        .as_ref()
        .is_some_and(|id| !round.opened.members.contains(id));
    // Without a loop a merge run alone speaks for its panel. The record falls
    // back to the reviewers when it failed; the factory waits for the lead.
    let merge = (!loop_on).then(|| merge_report(facts, round)).flatten();
    review.outcome = match merge {
        Some(report) => report.as_ref().and_then(review_outcome),
        None if blocking > 0 => Some(outcome::BLOCKING),
        None if loop_on || verdicts().all(approves) => Some(outcome::CLEAN),
        None => None,
    };
    review.growth_stop = matches!(
        &record.step,
        Some(
            LoopStep::AskOwner {
                reason: LoopReason::Growth { .. }
            } | LoopStep::Stop {
                reason: LoopReason::Growth { .. }
            }
        )
    );
    review.split = !by_loop && !merged && verdicts().any(approves);
    review
}

/// Reviews with no round on record, from before rounds were recorded: the
/// newest report speaks for all, but for a panel only its merge run does.
fn unrecorded_review(facts: &Facts, runs: &[&FactoryRun]) -> Review {
    let was_merged = |run: &&&FactoryRun| {
        let group = facts.groups.group_of_member(&run.id);
        group.is_some_and(|g| facts.groups.merging.contains_key(&g.group_id))
    };
    let mut speaking = runs.iter().rev().filter(|run| !was_merged(run));
    let newest = speaking.find_map(|r| report::<ReviewerReport>(r));
    Review {
        head: Head::NotRecorded,
        outcome: newest.as_ref().and_then(review_outcome),
        growth_stop: false,
        split: false,
        answer: None,
    }
}

#[cfg(test)]
mod tests;
