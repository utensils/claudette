//! Deterministic factory state machine: decides which mechanical transitions
//! the app can execute directly without waking the lead LLM.
//!
//! Pure planning and small event-log writes live here; the desktop executor
//! (`src-tauri/src/commands/factory/state_machine.rs`) performs the actual
//! workspace, session and send side effects.
//!
//! Handled deterministically (zero LLM round-trips):
//! - Clean `implement` completion -> spawn review.
//! - Review loop `FixThenReview` (or owner `RunRound`, or non-loop first
//!   `ChangesRequested`) -> resume worker for a fix round (respecting worker
//!   capacity and hot-file leases; queued silently when full).
//! - Clean `fix` completion -> spawn next review round when allowed (or,
//!   without `auto_approve_tasks`, advance to the owner's approval when no
//!   further review is needed).
//! - Review passed (`Converged`, `AcceptOpen`, owner `Accept`, or clean
//!   single-round `Approve`) -> move straight to `awaiting_approval` (opening
//!   an owner approval action when `auto_approve_tasks` is off, moving
//!   straight to `done` in `per_task_pr` mode without `merge_after_approval`
//!   when `auto_approve_tasks` is on, or waking the lead once to merge and
//!   finish in `integration_branch` / `merge_after_approval` mode).
//! - Auto-approval rests on `review_evidence`: a review of the task's current
//!   work passed. Without it the owner is asked instead.
//! - Owner approval in `per_task_pr` without `merge_after_approval` -> move
//!   straight to `done`.
//! - Ready `backlog` tasks (non-empty `spec`, met `depends_on`, unblocked, no
//!   hot-file conflict) -> fill open worker slots in `sort_order` whenever
//!   the lead is not mid-turn.
//!
//! Everything that requires judgment (initial planning, thin owner-added
//! tasks, `blocked` / `needs_decision` / `failed` / `timed_out` runs,
//! subagent prompts, owner change requests, integration-branch merges and
//! conflicts) still wakes the lead.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::db::Database;
use crate::model::factory_review_loop::LoopStep;
use crate::model::{
    BlockingFinding, DeliveryMode, Factory, FactoryEvent, FactoryEventKind, FactoryRun,
    FactoryStatus, FactoryTask, LeaseKind, Recipe, ReviewVerdict, ReviewerReport, RoleKind,
    RunStatus, TaskRisk, TaskStage, WorkerReport, WorkerReportStatus,
};

use super::approval::{self, TaskApproval};
use super::leases::hot_file_resource;
use super::orchestration::{
    self, LEAD_WOKEN, OWNER_TASK_ADDED, RUN_ATTENTION_CLEARED, RUN_NEEDS_ATTENTION,
    WAKE_BATCH_LIMIT,
};
use super::owner_review::OWNER_CHANGES_REQUESTED;
use super::review_evidence;
use super::review_merge::{self as groups, GroupIndex};
use super::review_rounds::{self as rounds, LoopAnswer, TaskLoop};
use super::runs;
use super::{Result, one_line, parse_time};

/// `data.event` of the note marking an upstream wake event as handled by the
/// deterministic state machine so it does not wake the lead.
pub const AUTO_TRANSITION: &str = "auto_transition";
/// `run_id` prefix for [`AUTO_TRANSITION`] deduplication per trigger event id.
const AUTO_HANDLED_PREFIX: &str = "auto-handled:";
/// `data.event` of the note recording that a task was auto-approved under
/// `FactoryPermissions::auto_approve_tasks`.
pub const AUTO_APPROVED: &str = "auto_approved";
/// `data.event` of the note waking the lead once to merge an auto-approved
/// task (in `integration_branch` mode or when `merge_after_approval` is on).
pub const TASK_READY_TO_INTEGRATE: &str = "task_ready_to_integrate";

/// What happens after a task's review passes cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConvergenceOutcome {
    /// Move to `awaiting_approval` and open an owner approval action (no lead wake).
    AskOwnerApproval,
    /// Auto-approve and move straight to `done` (no human click, no lead wake).
    AutoApproveAndDone,
    /// Auto-approve, move to `awaiting_approval`, and wake the lead once to
    /// merge onto the integration branch / merge the PR and mark `done`.
    AutoApproveForLeadMerge,
}

/// One deterministic action for the desktop executor to carry out.
#[derive(Debug, Clone, PartialEq)]
pub enum NextAction {
    /// Start a review round on a task whose implement/fix run finished cleanly.
    SpawnReview {
        task_id: String,
        role_id: String,
        suppress_event_ids: Vec<i64>,
    },
    /// Start a fix round on a task whose review requested blocking fixes.
    SpawnFix {
        task_id: String,
        parent_run_id: String,
        /// Empty when the review loop's ledger supplies the findings.
        blocking_findings: Vec<BlockingFinding>,
        suppress_event_ids: Vec<i64>,
    },
    /// Advance a task whose review passed cleanly.
    AdvanceApproved {
        task_id: String,
        outcome: ConvergenceOutcome,
        /// Stable per-round key so auto-approval notes / asks are written once.
        round_key: String,
        summary: String,
        suppress_event_ids: Vec<i64>,
    },
    /// Move an owner-approved `per_task_pr` task (without `merge_after_approval`)
    /// directly to `done`.
    FinishOwnerApproved {
        task_id: String,
        suppress_event_ids: Vec<i64>,
    },
    /// Dispatch a ready backlog task into an available worker slot.
    DispatchBacklog { task_id: String, role_id: String },
}

/// Events belonging to a transition that is legitimately queued waiting on
/// worker capacity or a hot-file lease (so the lead does not need to wake).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredSuppression {
    pub task_id: String,
    pub event_ids: Vec<i64>,
    pub reason: &'static str,
}

/// Output of one pure planning pass over a factory.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AdvancePlan {
    pub actions: Vec<NextAction>,
    pub deferred_suppressions: Vec<DeferredSuppression>,
}

/// How a converged task should be handled given the factory's permissions and
/// delivery mode.
pub fn convergence_outcome(factory: &Factory) -> ConvergenceOutcome {
    if !factory.permissions.auto_approve_tasks {
        return ConvergenceOutcome::AskOwnerApproval;
    }
    if factory.delivery_mode == DeliveryMode::IntegrationBranch
        || factory.permissions.merge_after_approval
    {
        ConvergenceOutcome::AutoApproveForLeadMerge
    } else {
        ConvergenceOutcome::AutoApproveAndDone
    }
}

/// Deterministically choose an `implement` role for `task`:
/// 1. explicit `task.implement_role` if valid in `recipe`;
/// 2. role whose id matches `task.risk` (`"risky"` / `"routine"`);
/// 3. first `Implement` role in `recipe`.
pub fn resolve_implement_role(recipe: &Recipe, task: &FactoryTask) -> Option<String> {
    let impl_roles: Vec<&crate::model::RecipeRole> = recipe
        .roles
        .iter()
        .filter(|r| r.kind == RoleKind::Implement)
        .collect();
    if let Some(explicit) = task
        .implement_role
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && impl_roles.iter().any(|r| r.id == explicit)
    {
        return Some(explicit.to_string());
    }
    let needle = match task.risk {
        TaskRisk::Risky => "risky",
        TaskRisk::Routine => "routine",
    };
    if let Some(matched) = impl_roles
        .iter()
        .find(|r| r.id.to_ascii_lowercase().contains(needle))
    {
        return Some(matched.id.clone());
    }
    impl_roles.first().map(|r| r.id.clone())
}

/// Deterministically choose a `review` role for `task`:
/// 1. `prior_role` from an earlier round in the same epoch, if still valid;
/// 2. explicit `task.review_role` if valid in `recipe`;
/// 3. role matching `task.risk` (`"risky"` / `"panel"` / multi-agent for risky;
///    `"routine"` / single-agent for routine);
/// 4. first `Review` role in `recipe`.
pub fn resolve_review_role(
    recipe: &Recipe,
    task: &FactoryTask,
    prior_role: Option<&str>,
) -> Option<String> {
    let review_roles: Vec<&crate::model::RecipeRole> = recipe
        .roles
        .iter()
        .filter(|r| r.kind == RoleKind::Review)
        .collect();
    for explicit in [prior_role, task.review_role.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if review_roles.iter().any(|r| r.id == explicit) {
            return Some(explicit.to_string());
        }
    }
    match task.risk {
        TaskRisk::Risky => {
            if let Some(matched) = review_roles.iter().find(|r| {
                let lower = r.id.to_ascii_lowercase();
                lower.contains("risky") || lower.contains("panel") || r.agents.len() > 1
            }) {
                return Some(matched.id.clone());
            }
        }
        TaskRisk::Routine => {
            if let Some(matched) = review_roles
                .iter()
                .find(|r| r.id.to_ascii_lowercase().contains("routine"))
            {
                return Some(matched.id.clone());
            }
            if let Some(single) = review_roles.iter().find(|r| r.agents.len() == 1) {
                return Some(single.id.clone());
            }
        }
    }
    review_roles.first().map(|r| r.id.clone())
}

// ----- event suppression & state-machine notes -----

/// Event ids in `factory_id` that were already handled by the state machine
/// and must not generate a wake line for the lead.
pub fn suppressed_event_ids(db: &Database, factory_id: &str) -> Result<HashSet<i64>> {
    let notes = db.list_factory_notes_any(factory_id, &[AUTO_TRANSITION])?;
    let mut ids = HashSet::with_capacity(notes.len());
    for note in notes {
        if let Some(id) = note
            .run_id
            .as_deref()
            .and_then(|r| r.strip_prefix(AUTO_HANDLED_PREFIX))
            .and_then(|s| s.parse::<i64>().ok())
        {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// Record that `event_ids` were handled by the state machine, once per id.
pub fn suppress_events(
    db: &Database,
    factory_id: &str,
    task_id: Option<&str>,
    event_ids: &[i64],
    action: &str,
) -> Result<()> {
    for &event_id in event_ids {
        let key = format!("{AUTO_HANDLED_PREFIX}{event_id}");
        db.insert_factory_run_note_once(
            factory_id,
            task_id,
            &key,
            AUTO_TRANSITION,
            &format!("Handled automatically: {action}"),
        )?;
    }
    Ok(())
}

/// Record once that `task_id` was auto-approved for `round_key`.
pub fn record_auto_approved(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    round_key: &str,
) -> Result<bool> {
    let key = format!("auto-approved:{task_id}:{round_key}");
    Ok(db
        .insert_factory_run_note_once(
            factory_id,
            Some(task_id),
            &key,
            AUTO_APPROVED,
            "Auto-approved after review passed (standing permission)",
        )?
        .is_some())
}

fn ready_key(task_id: &str, round_key: &str) -> String {
    format!("ready-to-integrate:{task_id}:{round_key}")
}

/// Record once that `task_id` passed review and is ready for the lead to
/// integrate/merge and mark `done`. Returns whether a new note was written.
pub fn record_ready_to_integrate(
    db: &Database,
    factory: &Factory,
    task: &FactoryTask,
    round_key: &str,
    summary: &str,
) -> Result<bool> {
    let key = ready_key(&task.id, round_key);
    if db.factory_run_note_exists(&key, TASK_READY_TO_INTEGRATE)? {
        return Ok(false);
    }
    let body = if factory.delivery_mode == DeliveryMode::IntegrationBranch {
        let branch = factory
            .integration_branch
            .as_deref()
            .unwrap_or("the integration branch");
        format!(
            "passed review (auto-approved): merge onto `{branch}`, verify, and mark done{}",
            summary_suffix(summary)
        )
    } else {
        format!(
            "passed review (auto-approved): merge the pull request and mark done{}",
            summary_suffix(summary)
        )
    };
    let data = serde_json::json!({
        "event": TASK_READY_TO_INTEGRATE,
        "run_id": key,
        "round_key": round_key,
    });
    db.insert_factory_event(
        &factory.id,
        Some(&task.id),
        Some(&key),
        FactoryEventKind::Note,
        &body,
        Some(&data),
    )?;
    Ok(true)
}

fn summary_suffix(summary: &str) -> String {
    let clean = one_line(summary, 140);
    if clean.is_empty() {
        String::new()
    } else {
        format!(" ({clean})")
    }
}

/// Format a [`TASK_READY_TO_INTEGRATE`] note as a wake line for the lead.
pub(crate) fn ready_to_integrate_wake_item(
    db: &Database,
    event: &FactoryEvent,
) -> Result<Option<orchestration::WakeItem>> {
    let Some(task_id) = event.task_id.as_deref() else {
        return Ok(None);
    };
    let task_title = db
        .get_factory_task(task_id)?
        .map(|t| one_line(&t.title, orchestration::WAKE_TITLE_CHARS))
        .unwrap_or_else(|| task_id.to_string());
    Ok(Some(orchestration::WakeItem {
        event_id: event.id,
        run_id: task_id.to_string(),
        role: "auto-approved".to_string(),
        task_title,
        outcome: event.body.clone(),
        summary: None,
        detail: None,
    }))
}

// ----- planning -----

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

fn worker_report(run: &FactoryRun) -> Option<WorkerReport> {
    if run.status != RunStatus::Completed {
        return None;
    }
    serde_json::from_value(run.report.clone()?).ok()
}

pub(super) fn reviewer_report(run: &FactoryRun) -> Option<ReviewerReport> {
    if run.status != RunStatus::Completed {
        return None;
    }
    serde_json::from_value(run.report.clone()?).ok()
}

/// Runs on `task` belonging to its current workspace/epoch (ignoring runs
/// detached by an earlier `task_restart`).
pub(super) fn current_epoch_runs<'a>(
    task: &FactoryTask,
    task_runs: &[&'a FactoryRun],
) -> Vec<&'a FactoryRun> {
    match task.workspace_id.as_deref() {
        Some(ws) => task_runs
            .iter()
            .copied()
            .filter(|r| r.workspace_id.as_deref() == Some(ws))
            .collect(),
        None => Vec::new(),
    }
}

/// Pending wake-eligible events since the wake cursor belonging to `task_id`
/// that have not already been suppressed.
fn task_wake_event_ids(
    pending_events: &[FactoryEvent],
    suppressed: &HashSet<i64>,
    task_id: &str,
    run_tasks: &HashMap<&str, &str>,
) -> Vec<i64> {
    pending_events
        .iter()
        .filter(|e| !suppressed.contains(&e.id))
        .filter(|e| {
            let belongs = e.task_id.as_deref() == Some(task_id)
                || e.run_id
                    .as_deref()
                    .and_then(|rid| run_tasks.get(rid).copied())
                    == Some(task_id);
            if !belongs {
                return false;
            }
            match e.kind {
                FactoryEventKind::RunSettled | FactoryEventKind::OwnerActionDone => true,
                FactoryEventKind::Note => matches!(
                    e.data
                        .as_ref()
                        .and_then(|d| d.get("event"))
                        .and_then(|v| v.as_str()),
                    Some(
                        groups::REVIEW_GROUP_RESOLVED
                            | rounds::REVIEW_ROUND_RESOLVED
                            | rounds::REVIEW_LOOP_ANSWER
                    )
                ),
                _ => false,
            }
        })
        .map(|e| e.id)
        .collect()
}

/// Pending wake events since the factory's wake cursor, matching the exact
/// filter `orchestration::pending_wake` reads.
fn pending_wake_events(db: &Database, factory_id: &str) -> Result<Vec<FactoryEvent>> {
    let cursor = db.factory_wake_cursor(factory_id, LEAD_WOKEN)?;
    Ok(db.list_factory_wake_events(
        factory_id,
        cursor,
        &[
            RUN_NEEDS_ATTENTION,
            RUN_ATTENTION_CLEARED,
            OWNER_CHANGES_REQUESTED,
            OWNER_TASK_ADDED,
            groups::REVIEW_GROUP_RESOLVED,
            super::stall::RUN_SILENT,
            rounds::REVIEW_ROUND_RESOLVED,
            rounds::REVIEW_LOOP_ANSWER,
            TASK_READY_TO_INTEGRATE,
        ],
        WAKE_BATCH_LIMIT,
    )?)
}

fn task_hot_file_keys(
    repository_id: &str,
    task: &FactoryTask,
    case_insensitive: bool,
) -> Result<Vec<String>> {
    task.hot_files
        .iter()
        .map(|p| hot_file_resource(repository_id, p, case_insensitive))
        .collect()
}

fn conflicts_with(keys: &[String], held: &HashSet<String>) -> bool {
    keys.iter().any(|k| held.contains(k))
}

struct FixCandidate {
    task_id: String,
    parent_run_id: String,
    blocking_findings: Vec<BlockingFinding>,
    suppress_event_ids: Vec<i64>,
    hot_file_keys: Vec<String>,
}

/// Plan the next deterministic transitions for `factory_id`.
///
/// `lead_busy`: when `true`, skips dispatching brand-new `backlog` tasks so
/// we do not race with a lead mid-turn while it creates and links tasks.
/// In-flight/review transitions still proceed even while the lead is busy.
pub fn plan_next_actions(
    db: &Database,
    factory_id: &str,
    lead_busy: bool,
    case_insensitive_paths: bool,
) -> Result<AdvancePlan> {
    let factory = super::state::get_factory(db, factory_id)?;
    if factory.status != FactoryStatus::Active {
        return Ok(AdvancePlan::default());
    }
    if super::lead_hold::wakes_held(db, factory_id)? {
        return Ok(AdvancePlan::default());
    }
    let spend = runs::can_spawn(db, factory_id)?;
    if super::budget_hold::holds(&factory, &spend).is_some() {
        return Ok(AdvancePlan::default());
    }

    let tasks = db.list_factory_tasks(factory_id)?;
    let runs = db.list_factory_runs(factory_id)?;
    let open_actions = db.list_open_factory_owner_actions(factory_id)?;
    let loops = rounds::factory_loops(db, &factory.recipe, &tasks, &open_actions)?;
    let groups_index = GroupIndex::load(db, factory_id)?;
    let approvals = approval::round_states(db, factory_id)?;
    let suppressed = suppressed_event_ids(db, factory_id)?;
    let pending_events = pending_wake_events(db, factory_id)?;

    let mut runs_by_task: HashMap<&str, Vec<&FactoryRun>> = HashMap::new();
    let mut run_tasks: HashMap<&str, &str> = HashMap::new();
    for run in &runs {
        if let Some(tid) = run.task_id.as_deref() {
            runs_by_task.entry(tid).or_default().push(run);
            run_tasks.insert(run.id.as_str(), tid);
        }
    }

    let mut held_hot_files: HashSet<String> = db
        .list_factory_leases(factory_id)?
        .into_iter()
        .filter(|l| l.kind == LeaseKind::HotFile)
        .map(|l| l.resource)
        .collect();

    let mut plan = AdvancePlan::default();
    let mut fix_candidates: Vec<FixCandidate> = Vec::new();
    let empty_runs: Vec<&FactoryRun> = Vec::new();

    // ----- Pass 1: zero-capacity transitions (reviews, approvals, completions) -----
    for task in &tasks {
        if task.blocked_reason.is_some() {
            continue;
        }
        let task_runs = runs_by_task
            .get(task.id.as_str())
            .map(Vec::as_slice)
            .unwrap_or(&empty_runs);
        let has_active_run = task_runs.iter().any(|r| is_unsettled(r));
        let loop_state = loops.get(&task.id);
        let has_unresolved_round = loop_state
            .and_then(TaskLoop::latest)
            .is_some_and(|r| r.resolved.is_none());
        let review_open = groups::review_in_progress(db, factory_id, &task.id)?;
        if has_active_run || has_unresolved_round || review_open {
            continue;
        }

        let epoch_runs = current_epoch_runs(task, task_runs);
        let suppress_ids = task_wake_event_ids(&pending_events, &suppressed, &task.id, &run_tasks);

        match task.stage {
            TaskStage::InFlight => {
                let Some(last_worker) = epoch_runs
                    .iter()
                    .rev()
                    .find(|r| matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix))
                    .copied()
                else {
                    continue;
                };
                // Only advance if no review already ran after this worker run.
                let last_worker_pos = epoch_runs
                    .iter()
                    .rposition(|r| r.id == last_worker.id)
                    .unwrap_or(0);
                let reviewed_since = epoch_runs[last_worker_pos + 1..]
                    .iter()
                    .any(|r| matches!(r.role_kind, RoleKind::Review | RoleKind::MergeReview));
                if reviewed_since {
                    continue;
                }
                let Some(report) = worker_report(last_worker) else {
                    continue;
                };
                if report.status != WorkerReportStatus::Completed {
                    // Blocked or NeedsDecision -> let lead wake and handle.
                    continue;
                }
                if task.workspace_id.is_none() {
                    continue;
                }
                // Work from before the owner's change request: the fix they
                // asked for comes first, not another review.
                if factory.permissions.auto_approve_tasks
                    && loop_state.is_some_and(|l| l.change_request_after(last_worker))
                {
                    continue;
                }
                let prior_role = loop_state
                    .and_then(TaskLoop::latest)
                    .map(|r| r.opened.role_id.as_str());
                let Some(review_role) = resolve_review_role(&factory.recipe, task, prior_role)
                else {
                    continue;
                };

                if last_worker.role_kind == RoleKind::Implement {
                    if rounds::ensure_review_round_allowed(db, &factory.recipe, task, &review_role)
                        .is_ok()
                    {
                        plan.actions.push(NextAction::SpawnReview {
                            task_id: task.id.clone(),
                            role_id: review_role,
                            suppress_event_ids: suppress_ids,
                        });
                    }
                } else {
                    // Fix completed cleanly.
                    let loop_on = loop_state.is_some_and(TaskLoop::is_on);
                    if loop_on {
                        if rounds::ensure_review_round_allowed(
                            db,
                            &factory.recipe,
                            task,
                            &review_role,
                        )
                        .is_ok()
                        {
                            plan.actions.push(NextAction::SpawnReview {
                                task_id: task.id.clone(),
                                role_id: review_role,
                                suppress_event_ids: suppress_ids,
                            });
                        }
                    } else {
                        // No review loop: risky tasks get one verification review after
                        // their first fix; routine tasks go straight to the
                        // owner. With auto-approve nobody would look at the
                        // fix, so it is always reviewed.
                        let review_rounds_done = loop_state.map_or(0, |l| l.counted());
                        if factory.permissions.auto_approve_tasks
                            || (task.risk == TaskRisk::Risky && review_rounds_done < 2)
                        {
                            plan.actions.push(NextAction::SpawnReview {
                                task_id: task.id.clone(),
                                role_id: review_role,
                                suppress_event_ids: suppress_ids,
                            });
                        } else {
                            plan.actions.push(NextAction::AdvanceApproved {
                                task_id: task.id.clone(),
                                outcome: convergence_outcome(&factory),
                                round_key: format!("fix:{}", last_worker.id),
                                summary: report.summary,
                                suppress_event_ids: suppress_ids,
                            });
                        }
                    }
                }
            }
            TaskStage::InReview => {
                let latest_worker = epoch_runs
                    .iter()
                    .rev()
                    .find(|r| matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix))
                    .copied();
                // With auto-approve only the evidence advances a task. Where
                // it is missing (a failed reviewer, a panel nobody merged)
                // the events stay unhandled and wake the lead.
                let may_advance = !factory.permissions.auto_approve_tasks
                    || loop_state
                        .is_some_and(|l| review_evidence::evidence(&epoch_runs, l).is_ok());
                if let Some(state) = loop_state.filter(|l| l.is_on()) {
                    let Some(latest) = state.latest() else {
                        continue;
                    };
                    let Some(resolved) = latest.resolved.as_ref() else {
                        continue;
                    };
                    if resolved.abandoned || !resolved.record.counts {
                        continue;
                    }
                    // Has a fix run already run after this round resolved?
                    let fixed_since = latest_worker.is_some_and(|w| {
                        w.role_kind == RoleKind::Fix
                            && match (
                                latest.resolved_at.as_deref().and_then(parse_time),
                                parse_time(&w.created_at),
                            ) {
                                (Some(res), Some(fix_t)) => fix_t >= res,
                                _ => false,
                            }
                    });
                    if fixed_since {
                        continue;
                    }
                    match (&resolved.record.step, latest.answer) {
                        (Some(LoopStep::Converged | LoopStep::AcceptOpen), _)
                        | (_, Some(LoopAnswer::Accept)) => {
                            if !may_advance {
                                continue;
                            }
                            let summary = resolved
                                .result_run_id
                                .as_deref()
                                .and_then(|id| epoch_runs.iter().find(|r| r.id == id))
                                .and_then(|r| reviewer_report(r))
                                .map(|r| r.summary)
                                .unwrap_or_default();
                            plan.actions.push(NextAction::AdvanceApproved {
                                task_id: task.id.clone(),
                                outcome: convergence_outcome(&factory),
                                round_key: latest.key.clone(),
                                summary,
                                suppress_event_ids: suppress_ids,
                            });
                        }
                        (Some(LoopStep::FixThenReview), None) | (_, Some(LoopAnswer::RunRound)) => {
                            if let Some(worker) = latest_worker {
                                let hot_file_keys = task_hot_file_keys(
                                    &factory.repository_id,
                                    task,
                                    case_insensitive_paths,
                                )?;
                                fix_candidates.push(FixCandidate {
                                    task_id: task.id.clone(),
                                    parent_run_id: worker.id.clone(),
                                    blocking_findings: Vec::new(),
                                    suppress_event_ids: suppress_ids,
                                    hot_file_keys,
                                });
                            }
                        }
                        _ => {}
                    }
                } else {
                    // Non-loop review: inspect the newest completed review or merge-review result.
                    let Some(result_run) =
                        latest_non_loop_review_result(&epoch_runs, &groups_index)
                    else {
                        continue;
                    };
                    let Some(report) = reviewer_report(result_run) else {
                        continue;
                    };
                    if report.verdict == ReviewVerdict::Approve && report.blocking.is_empty() {
                        if !may_advance {
                            continue;
                        }
                        plan.actions.push(NextAction::AdvanceApproved {
                            task_id: task.id.clone(),
                            outcome: convergence_outcome(&factory),
                            round_key: format!("review:{}", result_run.id),
                            summary: report.summary,
                            suppress_event_ids: suppress_ids,
                        });
                    } else if !report.blocking.is_empty() {
                        let fix_count = epoch_runs
                            .iter()
                            .filter(|r| r.role_kind == RoleKind::Fix)
                            .count();
                        if fix_count == 0
                            && let Some(worker) = latest_worker
                        {
                            let hot_file_keys = task_hot_file_keys(
                                &factory.repository_id,
                                task,
                                case_insensitive_paths,
                            )?;
                            fix_candidates.push(FixCandidate {
                                task_id: task.id.clone(),
                                parent_run_id: worker.id.clone(),
                                blocking_findings: report.blocking,
                                suppress_event_ids: suppress_ids,
                                hot_file_keys,
                            });
                        }
                    }
                }
            }
            TaskStage::AwaitingApproval => {
                if factory.delivery_mode == DeliveryMode::PerTaskPr
                    && !factory.permissions.merge_after_approval
                    && approvals
                        .get(&task.id)
                        .is_some_and(|r| r.approval() == TaskApproval::Approved)
                {
                    plan.actions.push(NextAction::FinishOwnerApproved {
                        task_id: task.id.clone(),
                        suppress_event_ids: suppress_ids,
                    });
                } else if factory.permissions.auto_approve_tasks
                    && !lead_busy
                    && approvals
                        .get(&task.id)
                        .is_none_or(|r| r.approval() == TaskApproval::NotRequested)
                    && let Some(state) = loop_state
                    && let Ok(passed) = review_evidence::evidence(&epoch_runs, state)
                {
                    // Auto-approval stopped halfway (the stage moved, then
                    // the app quit): finish it.
                    let outcome = convergence_outcome(&factory);
                    let handed_over = outcome == ConvergenceOutcome::AutoApproveForLeadMerge
                        && db.factory_run_note_exists(
                            &ready_key(&task.id, &passed.round_key),
                            TASK_READY_TO_INTEGRATE,
                        )?;
                    if !handed_over {
                        plan.actions.push(NextAction::AdvanceApproved {
                            task_id: task.id.clone(),
                            outcome,
                            round_key: passed.round_key,
                            summary: passed.summary,
                            suppress_event_ids: suppress_ids,
                        });
                    }
                }
            }
            TaskStage::Backlog | TaskStage::Done => {}
        }
    }

    // ----- Pass 2: worker-slot transitions (fixes first, then ready backlog) -----
    let mut remaining_slots = spend.capacity_left.max(0);

    for fix in fix_candidates {
        if remaining_slots > 0 && !conflicts_with(&fix.hot_file_keys, &held_hot_files) {
            remaining_slots -= 1;
            held_hot_files.extend(fix.hot_file_keys);
            plan.actions.push(NextAction::SpawnFix {
                task_id: fix.task_id,
                parent_run_id: fix.parent_run_id,
                blocking_findings: fix.blocking_findings,
                suppress_event_ids: fix.suppress_event_ids,
            });
        } else if !fix.suppress_event_ids.is_empty() {
            plan.deferred_suppressions.push(DeferredSuppression {
                task_id: fix.task_id,
                event_ids: fix.suppress_event_ids,
                reason: "fix queued for worker slot",
            });
        }
    }

    if !lead_busy && remaining_slots > 0 {
        let done_ids: HashSet<&str> = tasks
            .iter()
            .filter(|t| t.stage == TaskStage::Done)
            .map(|t| t.id.as_str())
            .collect();

        for task in &tasks {
            if remaining_slots <= 0 {
                break;
            }
            if task.stage != TaskStage::Backlog
                || task.blocked_reason.is_some()
                || task.spec.trim().is_empty()
            {
                continue;
            }
            let task_runs = runs_by_task
                .get(task.id.as_str())
                .map(Vec::as_slice)
                .unwrap_or(&empty_runs);
            if task_runs.iter().any(|r| is_unsettled(r)) {
                continue;
            }
            if loops
                .get(&task.id)
                .and_then(TaskLoop::waiting_round)
                .is_some()
            {
                continue;
            }
            if !task
                .depends_on
                .iter()
                .all(|dep| done_ids.contains(dep.as_str()))
            {
                continue;
            }
            let hot_keys =
                task_hot_file_keys(&factory.repository_id, task, case_insensitive_paths)?;
            if conflicts_with(&hot_keys, &held_hot_files) {
                continue;
            }
            let Some(role_id) = resolve_implement_role(&factory.recipe, task) else {
                continue;
            };
            remaining_slots -= 1;
            held_hot_files.extend(hot_keys);
            plan.actions.push(NextAction::DispatchBacklog {
                task_id: task.id.clone(),
                role_id,
            });
        }
    }

    Ok(plan)
}

/// Whether `factory_id` has any review group, review round, or state-machine
/// transition ready to run right now. Called after reading `pending_wake` so a
/// run that settled between `advance_with` and `pending_wake` is handled
/// deterministically instead of leaking into a spurious lead wake.
pub fn has_pending_automation(
    db: &Database,
    factory_id: &str,
    lead_busy: bool,
    case_insensitive_paths: bool,
) -> Result<bool> {
    let now = chrono::Utc::now();
    for group in groups::unresolved_groups(db, factory_id)? {
        if !matches!(
            groups::group_state(db, &group, now)?,
            groups::GroupState::Pending | groups::GroupState::Resolved
        ) {
            return Ok(true);
        }
    }
    if rounds::resolve::has_ready_round(db, factory_id, now)? {
        return Ok(true);
    }
    let plan = plan_next_actions(db, factory_id, lead_busy, case_insensitive_paths)?;
    Ok(!plan.actions.is_empty() || !plan.deferred_suppressions.is_empty())
}

/// For a task without a review loop, find the newest completed review result
/// (`MergeReview` when a group merged, or standalone `Review` not belonging
/// to an unresolved/merged group).
fn latest_non_loop_review_result<'a>(
    epoch_runs: &[&'a FactoryRun],
    groups_index: &GroupIndex,
) -> Option<&'a FactoryRun> {
    epoch_runs
        .iter()
        .rev()
        .copied()
        .find(|r| match r.role_kind {
            RoleKind::MergeReview => r.status == RunStatus::Completed,
            RoleKind::Review => {
                if r.status != RunStatus::Completed {
                    return false;
                }
                match groups_index.group_of_member(&r.id) {
                    None => true,
                    Some(group) => {
                        groups_index.is_resolved(&group.group_id)
                            && !groups_index.merging.contains_key(&group.group_id)
                    }
                }
            }
            _ => false,
        })
}

#[cfg(test)]
mod tests;
