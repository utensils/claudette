//! Review groups: several reviewers on one change, and the run that merges
//! their reports.
//!
//! A review role with more than one agent fans out: one review run per
//! agent. The member run ids are chosen first and the group is **sealed**
//! by a `note` event (`data.event = "review_group"`, `run_id` = the group
//! id, `data.members` = the run ids) BEFORE any member is planned, so a
//! group always has its full size; a member that is never planned is
//! recorded (`review_member_unplanned`) and counts as failed. A task has at
//! most one open group (D35). The group lives in the event log, so no
//! column changes and a restart loses nothing.
//!
//! When every member has settled the group resolves exactly once:
//! - two or more valid reports: one `merge_review` run is planned. Deciding
//!   and planning happen in one transaction ([`start_group_merge`]), which
//!   also writes the `review_group_merging` note naming the merge run, so a
//!   second caller (another connection, a supervisor tick) finds the group
//!   resolved and plans nothing;
//! - one valid report: a `review_group_resolved` note names it as the
//!   group's result, and the failed reviewers;
//! - none: a `review_group_resolved` note says the group failed.
//!
//! The lead hears about a group once: member settles are kept out of the
//! wake batch, and the line comes from the merge run's settle or the
//! `review_group_resolved` note.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::{
    FactoryEvent, FactoryRun, FactoryStatus, RecipeAgent, ReviewVerdict, ReviewerReport, RoleKind,
    RunStatus, SpawnBlock, SpawnDecision,
};

use super::outcome::{PlanRunOutcome, RunPlan};
use super::recipe::{self, ResolvedRole};
use super::runs::{MAX_REPORT_BYTES, QUEUED_RUN_GRACE};
use super::{FactoryError, Result, parse_time};

/// Prefix of a review-group id, so it never looks like a run id.
pub const GROUP_PREFIX: &str = "review-group-";
/// `data.event` of the note that seals a group with its members.
pub const REVIEW_GROUP: &str = "review_group";
/// `data.event` of the note written with the merge run, in its transaction.
pub const REVIEW_GROUP_MERGING: &str = "review_group_merging";
/// `data.event` of the note that resolves a group without a merge run.
pub const REVIEW_GROUP_RESOLVED: &str = "review_group_resolved";
/// `data.event` of the note recording that a run used a fallback agent.
pub const FALLBACK_USED: &str = "fallback_used";
/// `data.event` of the note recording that a sealed member was never
/// planned (refused by the gate, a duplicate fallback, ...).
pub const MEMBER_UNPLANNED: &str = "review_member_unplanned";
/// The longest reviewer tally a wake line carries.
pub const TALLY_CHARS: usize = 400;

pub mod accounting;
pub use accounting::Source;

/// A new review-group id.
pub fn new_group_id() -> String {
    format!("{GROUP_PREFIX}{}", uuid::Uuid::new_v4())
}

/// A sealed review group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewGroup {
    pub group_id: String,
    pub factory_id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    /// The review role the members ran.
    pub role_id: String,
    /// Reviewer run ids, in the role's agent order. Named before any is
    /// planned, so a member may have no run (see [`MEMBER_UNPLANNED`]).
    pub members: Vec<String>,
    /// When the group was sealed (the seal note's time); empty before.
    #[serde(default, skip_serializing)]
    pub sealed_at: String,
}

impl ReviewGroup {
    fn from_note(event: &FactoryEvent) -> Option<Self> {
        let mut group: Self = serde_json::from_value(event.data.clone()?).ok()?;
        group.sealed_at = event.created_at.clone();
        Some(group)
    }
}

/// What [`seal_group`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SealOutcome {
    Sealed,
    /// The task already has an open group (D35): refused, nothing written.
    ReviewInProgress,
}

/// Seal a group BEFORE any member is planned, so the group always has its
/// full size. Refused while the task has an open group: sealed, not
/// resolved, and its merge run (if any) still unsettled. One transaction.
pub fn seal_group(db: &Database, group: &ReviewGroup) -> Result<SealOutcome> {
    let task_id = group
        .task_id
        .as_deref()
        .ok_or_else(|| FactoryError::Invalid("a review group needs a task".into()))?;
    let data = serde_json::to_value(group).expect("a group always serializes");
    let body = format!("Review group of {} reviewers", group.members.len());
    let sealed = db.seal_review_group_checked(
        &group.factory_id,
        task_id,
        &group.group_id,
        (REVIEW_GROUP, REVIEW_GROUP_MERGING, REVIEW_GROUP_RESOLVED),
        &body,
        &data,
    )?;
    Ok(if sealed {
        SealOutcome::Sealed
    } else {
        SealOutcome::ReviewInProgress
    })
}

/// Record that a sealed member will never have a run, and why, so the
/// group need not wait for it.
pub fn record_member_unplanned(
    db: &Database,
    group: &ReviewGroup,
    member_id: &str,
    agent: &RecipeAgent,
    reason: &str,
) -> Result<()> {
    db.insert_factory_note_once_with(
        &group.factory_id,
        group.task_id.as_deref(),
        member_id,
        MEMBER_UNPLANNED,
        &[],
        "Review group member not started",
        &serde_json::json!({
            "group_id": group.group_id,
            "label": agent_label(agent),
            "reason": reason,
        }),
    )?;
    Ok(())
}

/// Record that `run` runs on a fallback agent because `from` was not usable.
/// `abandoned_session` is the tab the run left (its send failed there): it
/// stays capped at `review` (D31) through this note.
pub fn record_fallback(
    db: &Database,
    run: &FactoryRun,
    from: &RecipeAgent,
    reason: &str,
    abandoned_session: Option<&str>,
) -> Result<()> {
    let data = serde_json::json!({
        "abandoned_session": abandoned_session,
        "from": from,
        "from_label": agent_label(from),
        "to": {
            "backend_id": run.backend_id,
            "model": run.model,
            "effort": run.effort,
        },
        "reason": reason,
    });
    db.insert_factory_note_once_with(
        &run.factory_id,
        run.task_id.as_deref(),
        &run.id,
        FALLBACK_USED,
        &[],
        &format!("Fallback agent used instead of {}", agent_label(from)),
        &data,
    )?;
    Ok(())
}

/// Move an unsettled run to a fresh session on `agent` (a member retried on
/// its fallback after its send failed).
pub fn rebind_run(
    db: &Database,
    run_id: &str,
    chat_session_id: &str,
    agent: &RecipeAgent,
) -> Result<FactoryRun> {
    db.rebind_factory_run(
        run_id,
        chat_session_id,
        agent.backend_id.as_deref(),
        agent.model.as_deref(),
        agent.effort.as_deref(),
    )?
    .ok_or_else(|| FactoryError::IllegalRunStatus {
        run_id: run_id.to_string(),
        status: RunStatus::Failed,
        action: "move to its fallback",
    })
}

/// A factory's review groups and how each resolved, from two reads.
#[derive(Debug, Clone, Default)]
pub struct GroupIndex {
    pub groups: Vec<ReviewGroup>,
    /// Group id → its `review_group_merging` note data.
    pub merging: HashMap<String, serde_json::Value>,
    /// Group id → its `review_group_resolved` note data.
    pub resolved: HashMap<String, serde_json::Value>,
}

impl GroupIndex {
    /// Two reads: the seal notes, then the merging and resolved notes.
    pub fn load(db: &Database, factory_id: &str) -> Result<Self> {
        let groups = db
            .list_factory_notes(factory_id, REVIEW_GROUP)?
            .iter()
            .filter_map(ReviewGroup::from_note)
            .collect();
        let mut index = Self {
            groups,
            ..Default::default()
        };
        for note in
            db.list_factory_notes_any(factory_id, &[REVIEW_GROUP_MERGING, REVIEW_GROUP_RESOLVED])?
        {
            let (Some(group), Some(data)) = (note.run_id.clone(), note.data.clone()) else {
                continue;
            };
            match data.get("event").and_then(|v| v.as_str()) {
                Some(REVIEW_GROUP_MERGING) => index.merging.insert(group, data),
                Some(REVIEW_GROUP_RESOLVED) => index.resolved.insert(group, data),
                _ => None,
            };
        }
        Ok(index)
    }

    pub fn is_resolved(&self, group_id: &str) -> bool {
        self.merging.contains_key(group_id) || self.resolved.contains_key(group_id)
    }

    pub fn unresolved(&self) -> Vec<ReviewGroup> {
        self.groups
            .iter()
            .filter(|g| !self.is_resolved(&g.group_id))
            .cloned()
            .collect()
    }

    pub fn group_of_member(&self, run_id: &str) -> Option<&ReviewGroup> {
        self.groups
            .iter()
            .find(|g| g.members.iter().any(|m| m == run_id))
    }

    /// The merging note of the group whose merge run is `merge_run_id`.
    pub fn merging_of_run(&self, merge_run_id: &str) -> Option<&serde_json::Value> {
        self.merging
            .values()
            .find(|d| d.get("merge_run_id").and_then(|v| v.as_str()) == Some(merge_run_id))
    }
}

/// The gates a review round must pass BEFORE its group is sealed, so a
/// round that cannot start leaves no group behind: no worker run active on
/// the task, a stage a review may start from, an active factory, budget
/// left. (Reviews take no worker slot, so capacity is not checked.)
pub fn ensure_review_can_start(db: &Database, task: &crate::model::FactoryTask) -> Result<()> {
    super::orchestration::ensure_reviewable(db, &task.id)?;
    super::runs::stage_rule(RoleKind::Review, task)?;
    let decision = super::runs::can_spawn(db, &task.factory_id)?;
    let over_budget = decision
        .budget_usd
        .is_some_and(|budget| decision.spent_usd >= budget);
    if decision.status != FactoryStatus::Active || over_budget {
        let blocked_by = if decision.status != FactoryStatus::Active {
            SpawnBlock::NotActive
        } else {
            SpawnBlock::OverBudget
        };
        return Err(FactoryError::SpawnRefused(SpawnDecision {
            allowed: false,
            blocked_by: Some(blocked_by),
            ..decision
        }));
    }
    Ok(())
}

/// Whether the task has an unsettled review or merge-review run: a review
/// in progress whatever the role's size (D35 for single-agent roles).
pub fn has_unsettled_review(db: &Database, task_id: &str) -> Result<bool> {
    Ok(crate::factory::runs::list_runs_for_task(db, task_id)?
        .iter()
        .any(|r| {
            matches!(r.role_kind, RoleKind::Review | RoleKind::MergeReview) && is_unsettled(r)
        }))
}

/// Whether a new review round on the task must be refused (D35): it has
/// an open review group, or an unsettled review or merge-review run.
pub fn review_in_progress(db: &Database, factory_id: &str, task_id: &str) -> Result<bool> {
    Ok(has_open_group(db, factory_id, task_id)? || has_unsettled_review(db, task_id)?)
}

/// Whether the task has an open review group (D35): one not resolved, or
/// whose merge run is still unsettled.
pub fn has_open_group(db: &Database, factory_id: &str, task_id: &str) -> Result<bool> {
    let index = GroupIndex::load(db, factory_id)?;
    for group in index
        .groups
        .iter()
        .filter(|g| g.task_id.as_deref() == Some(task_id))
    {
        if !index.is_resolved(&group.group_id) {
            return Ok(true);
        }
        let merge = index
            .merging
            .get(&group.group_id)
            .and_then(|d| d.get("merge_run_id"))
            .and_then(|v| v.as_str());
        if let Some(merge) = merge
            && db.get_factory_run(merge)?.is_some_and(|r| is_unsettled(&r))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every sealed group of a factory, oldest first.
pub fn groups(db: &Database, factory_id: &str) -> Result<Vec<ReviewGroup>> {
    Ok(GroupIndex::load(db, factory_id)?.groups)
}

/// The sealed group a reviewer run belongs to.
pub fn group_of_member(
    db: &Database,
    factory_id: &str,
    run_id: &str,
) -> Result<Option<ReviewGroup>> {
    Ok(GroupIndex::load(db, factory_id)?
        .group_of_member(run_id)
        .cloned())
}

/// Whether the group already resolved.
pub fn is_resolved(db: &Database, group_id: &str) -> Result<bool> {
    Ok(db.factory_run_note_exists(group_id, REVIEW_GROUP_MERGING)?
        || db.factory_run_note_exists(group_id, REVIEW_GROUP_RESOLVED)?)
}

/// Groups that have not resolved yet (two reads).
pub fn unresolved_groups(db: &Database, factory_id: &str) -> Result<Vec<ReviewGroup>> {
    Ok(GroupIndex::load(db, factory_id)?.unresolved())
}

fn is_valid_report(run: &FactoryRun) -> bool {
    run.status == RunStatus::Completed && run.report.is_some()
}

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

fn report_of(run: &FactoryRun) -> Option<ReviewerReport> {
    serde_json::from_value(run.report.clone()?).ok()
}

/// `backend/model` of an agent; `default` for an unset part.
pub fn agent_label(agent: &RecipeAgent) -> String {
    format!(
        "{}/{}",
        agent.backend_id.as_deref().unwrap_or("default"),
        agent.model.as_deref().unwrap_or("default")
    )
}

/// `backend/model` of a run.
pub fn run_label(run: &FactoryRun) -> String {
    agent_label(&RecipeAgent {
        backend_id: run.backend_id.clone(),
        model: run.model.clone(),
        effort: None,
        prompt: None,
    })
}

/// One reviewer's result, as stored in a group's notes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tally {
    pub label: String,
    pub run_id: String,
    /// The run's status, or `not_started`.
    pub status: String,
    #[serde(default)]
    pub verdict: Option<String>,
    #[serde(default)]
    pub blocking: Option<usize>,
    /// The recipe agent this run stood in for.
    #[serde(default)]
    pub fallback_from: Option<String>,
}

/// Each member's stored result: label, status, verdict, blocking count and
/// any fallback. Labels are made unique with `#n`.
pub fn member_tallies(db: &Database, group: &ReviewGroup) -> Result<Vec<Tally>> {
    let fallbacks: HashMap<String, String> = db
        .list_factory_notes(&group.factory_id, FALLBACK_USED)?
        .into_iter()
        .filter_map(|n| {
            let from = n.data.as_ref()?.get("from_label")?.as_str()?.to_string();
            Some((n.run_id?, from))
        })
        .collect();
    let unplanned: HashMap<String, (String, String)> = db
        .list_factory_notes(&group.factory_id, MEMBER_UNPLANNED)?
        .into_iter()
        .filter_map(|n| {
            let data = n.data.as_ref()?;
            let label = data.get("label")?.as_str()?.to_string();
            let reason = data.get("reason")?.as_str()?.to_string();
            Some((n.run_id?, (label, reason)))
        })
        .collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for id in &group.members {
        let run = db.get_factory_run(id)?;
        let never = unplanned.get(id);
        let base = match (&run, never) {
            (Some(run), _) => run_label(run),
            (None, Some((label, _))) => label.clone(),
            (None, None) => "a reviewer".into(),
        };
        let n = seen.entry(base.clone()).or_default();
        *n += 1;
        let label = if *n == 1 { base } else { format!("{base}#{n}") };
        let report = run.as_ref().and_then(report_of);
        out.push(Tally {
            label,
            run_id: id.clone(),
            status: match (&run, never) {
                (Some(run), _) => run.status.to_string(),
                (None, Some((_, reason))) => reason.clone(),
                (None, None) => "did not start".into(),
            },
            verdict: report.as_ref().map(|r| r.verdict.to_string()),
            blocking: report.as_ref().map(|r| r.blocking.len()),
            fallback_from: fallbacks.get(id).cloned(),
        });
    }
    Ok(out)
}

/// `reviewers: codex/m changes_requested 2 blocking, agy/m failed (fallback
/// for x); omitted: …`, one line, at most [`TALLY_CHARS`].
pub fn format_tallies(tallies: &[Tally], omitted: &[String]) -> String {
    let parts: Vec<String> = tallies
        .iter()
        .map(|t| {
            let mut part = match (&t.verdict, t.blocking) {
                (Some(v), Some(b)) => format!("{} {v} {b} blocking", t.label),
                _ => format!("{} {}", t.label, t.status),
            };
            if let Some(from) = &t.fallback_from {
                part.push_str(&format!(" (fallback for {from})"));
            }
            part
        })
        .collect();
    let mut text = format!("reviewers: {}", parts.join(", "));
    if !omitted.is_empty() {
        text.push_str(&format!("; omitted from the merge: {}", omitted.join(", ")));
    }
    super::orchestration::one_line_cut(&text, TALLY_CHARS).unwrap_or_default()
}

/// The tallies and omitted list stored in a group note's data.
pub fn tallies_of_note(data: &serde_json::Value) -> String {
    let tallies: Vec<Tally> = data
        .get("tallies")
        .and_then(|t| serde_json::from_value(t.clone()).ok())
        .unwrap_or_default();
    let omitted: Vec<String> = data
        .get("omitted")
        .and_then(|t| serde_json::from_value(t.clone()).ok())
        .unwrap_or_default();
    format_tallies(&tallies, &omitted)
}

/// The tallies of a merged group, then how many findings the merged report
/// dropped: `reviewers: … (2 dropped)`. The count is never cut.
pub fn merged_tallies(note: &serde_json::Value, report: Option<&serde_json::Value>) -> String {
    let tallies = tallies_of_note(note);
    match accounting::dropped_count(report) {
        0 => tallies,
        k => format!("{tallies} ({k} dropped)"),
    }
}

/// How a group resolves without a merge run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GroupOutcome {
    /// One valid report: it is the group's result.
    Single {
        result_run_id: String,
        failed: Vec<String>,
    },
    /// No valid report.
    Failed { failed: Vec<String> },
    /// Two or more valid reports, but no merge will run (budget reached,
    /// factory ended, role gone, a worker run started on the task): the
    /// lead reads the reports itself.
    MergeRefused { valid: Vec<String>, reason: String },
    /// The round never started (`spawn_review` returned an error before any
    /// member was planned). Silent: no wake line, and the task is free for
    /// another review.
    Abandoned { reason: String },
}

/// Where a group stands.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupState {
    /// Already resolved; nothing to do.
    Resolved,
    /// A member has not settled (or not been planned yet).
    Pending,
    /// Every member settled with two or more valid reports: merge them.
    Merge {
        role: Box<ResolvedRole>,
        valid: Vec<FactoryRun>,
    },
    /// Every member settled; record this outcome.
    Outcome(GroupOutcome),
}

/// Read a group's state at `now`. Pure read; [`record_outcome`] and
/// [`start_group_merge`] do the exactly-once writes. A member with no run
/// counts as failed once it is recorded unplanned, or once the group is
/// older than [`QUEUED_RUN_GRACE`] (its spawner died); until then the group
/// waits.
pub fn group_state(db: &Database, group: &ReviewGroup, now: DateTime<Utc>) -> Result<GroupState> {
    if is_resolved(db, &group.group_id)? {
        return Ok(GroupState::Resolved);
    }
    let old = parse_time(&group.sealed_at).is_none_or(|t| t + QUEUED_RUN_GRACE < now);
    let mut valid = Vec::new();
    let mut failed = Vec::new();
    for id in &group.members {
        match db.get_factory_run(id)? {
            Some(run) if is_unsettled(&run) => return Ok(GroupState::Pending),
            Some(run) if is_valid_report(&run) => valid.push(run),
            Some(_) => failed.push(id.clone()),
            None if old || db.factory_run_note_exists(id, MEMBER_UNPLANNED)? => {
                failed.push(id.clone())
            }
            None => return Ok(GroupState::Pending),
        }
    }
    if valid.len() < 2 {
        return Ok(GroupState::Outcome(match valid.pop() {
            None => GroupOutcome::Failed { failed },
            Some(run) => GroupOutcome::Single {
                result_run_id: run.id,
                failed,
            },
        }));
    }
    let refuse = |reason: String| {
        GroupState::Outcome(GroupOutcome::MergeRefused {
            valid: valid.iter().map(|r| r.id.clone()).collect(),
            reason,
        })
    };
    let Some(factory) = db.get_factory(&group.factory_id)? else {
        return Ok(refuse("the factory no longer exists".into()));
    };
    if matches!(
        factory.status,
        FactoryStatus::Completed | FactoryStatus::Archived
    ) {
        return Ok(refuse(format!("the factory is {}", factory.status)));
    }
    if let Some(task_id) = group.task_id.as_deref() {
        if db.get_factory_task(task_id)?.is_none() {
            return Ok(refuse("the task no longer exists".into()));
        }
        // D35: never merge while a worker is changing the code under review.
        if let Some(run) = super::orchestration::active_worker_run(db, task_id)? {
            return Ok(refuse(format!(
                "{} run {} started on the task",
                run.role_kind, run.id
            )));
        }
    }
    Ok(
        match recipe::resolve_role(&factory.recipe, &group.role_id) {
            Ok(role) => GroupState::Merge {
                role: Box::new(role),
                valid,
            },
            Err(e) => refuse(e.to_string()),
        },
    )
}

/// Write a group's outcome once, with each member's tally, unless the group
/// already resolved either way (checked in the same transaction). Returns
/// whether this call wrote it.
pub fn record_outcome(db: &Database, group: &ReviewGroup, outcome: &GroupOutcome) -> Result<bool> {
    let mut data = serde_json::to_value(outcome).expect("an outcome always serializes");
    if let serde_json::Value::Object(map) = &mut data {
        map.insert("group_id".into(), group.group_id.clone().into());
        map.insert("role_id".into(), group.role_id.clone().into());
        map.insert("members".into(), group.members.clone().into());
        map.insert(
            "tallies".into(),
            serde_json::to_value(member_tallies(db, group)?).expect("tallies serialize"),
        );
    }
    let body = match outcome {
        GroupOutcome::Single { .. } => "Review group resolved with one report",
        GroupOutcome::Failed { .. } => "Review group failed: no reviewer reported",
        GroupOutcome::MergeRefused { .. } => "Review group not merged",
        GroupOutcome::Abandoned { .. } => "Review group abandoned: no reviewer started",
    };
    Ok(db
        .insert_factory_note_once_with(
            &group.factory_id,
            group.task_id.as_deref(),
            &group.group_id,
            REVIEW_GROUP_RESOLVED,
            &[REVIEW_GROUP_MERGING],
            body,
            &data,
        )?
        .is_some())
}

/// The merge agent of a review role: the recipe's `merge.agent`, else the
/// role's first agent.
pub fn merge_agent(role: &ResolvedRole) -> RecipeAgent {
    role.merge
        .as_ref()
        .map(|m| m.agent.clone())
        .or_else(|| role.agents.first().cloned())
        .unwrap_or_default()
}

/// What [`start_group_merge`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum MergeStart {
    /// This call planned the merge run (queued) and resolved the group.
    Started(Box<FactoryRun>),
    /// Another caller resolved the group first; nothing written.
    AlreadyResolved,
    /// A member is unsettled, fewer than two reports are valid, or a worker
    /// run is active on the task. Nothing written.
    NotReady,
    /// The spawn gate refused (factory not active, or budget). Nothing
    /// written; `decision` says why.
    Refused(SpawnDecision),
}

/// Why the merge plan's transaction wrote nothing.
enum Gate {
    Db(rusqlite::Error),
    Factory(FactoryError),
    AlreadyResolved,
    NotReady,
}

impl From<rusqlite::Error> for Gate {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

/// Labels and report texts for the merge prompt, in member order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergeInputs {
    /// `(label, run id)` of each report included; labels are
    /// `backend/model`, so a finding id names a model.
    pub labels: Vec<(String, String)>,
    /// The validated reports as compact JSON, same order as `labels`, each
    /// blocking finding stamped with its `id`.
    pub reports: Vec<String>,
    /// Run ids of reports left out: only one whose stored text is over
    /// [`MAX_REPORT_BYTES`], which a validated report never is.
    pub omitted: Vec<String>,
    /// Every stamped finding, in prompt order: what the merged report must
    /// account for.
    pub sources: Vec<Source>,
}

/// The merge prompt's input: each valid member's stored report, never a
/// transcript, with its blocking findings stamped `<label>-<n>`. The input
/// grows with the panel: every report of at most [`MAX_REPORT_BYTES`]
/// (measured as stored, before stamping) is included, so no valid report is
/// left out for size, and the whole is at most that cap times the number
/// of reports plus the ids. A member's label is the one in `tallies` (the
/// group's [`member_tallies`]), so the prompt, the ids and the wake line
/// name a reviewer the same way; a run with no tally is labelled here, `#n`
/// marking a repeated `backend/model`.
pub fn merge_inputs(valid: &[FactoryRun], tallies: &[Tally]) -> MergeInputs {
    let mut inputs = MergeInputs {
        labels: Vec::new(),
        reports: Vec::new(),
        omitted: Vec::new(),
        sources: Vec::new(),
    };
    let mut seen: HashMap<String, usize> = HashMap::new();
    for run in valid {
        let Some(report) = run.report.as_ref() else {
            continue;
        };
        let label = match tallies.iter().find(|t| t.run_id == run.id) {
            Some(tally) => tally.label.clone(),
            None => {
                let base = run_label(run);
                let n = seen.entry(base.clone()).or_default();
                *n += 1;
                if *n == 1 { base } else { format!("{base}#{n}") }
            }
        };
        // Unreachable for a validated report: settling refuses a larger one.
        if report.to_string().len() > MAX_REPORT_BYTES {
            inputs.omitted.push(run.id.clone());
            continue;
        }
        let (stamped, sources) = accounting::stamp_report(&label, report);
        inputs.labels.push((label, run.id.clone()));
        inputs.reports.push(stamped.to_string());
        inputs.sources.extend(sources);
    }
    inputs
}

/// What a planned merge run was given, read back from its group's
/// `review_group_merging` note: the labels, ids and tallies recorded when
/// the run was planned, with each member's stored report stamped with the
/// recorded ids. The prompt is rendered from this, so the ids the merger
/// sees are the ids its report is checked against.
pub fn planned_merge_inputs(
    db: &Database,
    merge_run: &FactoryRun,
) -> Result<(MergeInputs, Vec<Tally>)> {
    let missing = |what: &str| {
        FactoryError::Invalid(format!("merge run {} has no recorded {what}", merge_run.id))
    };
    let index = GroupIndex::load(db, &merge_run.factory_id)?;
    let note = index
        .merging_of_run(&merge_run.id)
        .ok_or_else(|| missing("review group"))?;
    let field = |key: &str| note.get(key).cloned().unwrap_or(serde_json::Value::Null);
    let labels: Vec<(String, String)> =
        serde_json::from_value(field("labels")).map_err(|_| missing("reviewer labels"))?;
    let sources: Vec<Source> =
        serde_json::from_value(field("sources")).map_err(|_| missing("finding ids"))?;
    let omitted: Vec<String> = serde_json::from_value(field("omitted")).unwrap_or_default();
    let tallies: Vec<Tally> = serde_json::from_value(field("tallies")).unwrap_or_default();
    let mut reports = Vec::new();
    for (label, run_id) in &labels {
        let report = db
            .get_factory_run(run_id)?
            .and_then(|r| r.report)
            .ok_or_else(|| missing("reviewer report"))?;
        let ids: Vec<&str> = sources
            .iter()
            .filter(|s| &s.label == label)
            .map(|s| s.id.as_str())
            .collect();
        let stamped =
            accounting::stamp_with(&report, &ids).ok_or_else(|| missing("finding ids"))?;
        reports.push(stamped.to_string());
    }
    Ok((
        MergeInputs {
            labels,
            reports,
            omitted,
            sources,
        },
        tallies,
    ))
}

/// Put each reviewer's `backend/model` label on its `<reviewer_report>`
/// element in a rendered merge prompt (the renderer numbers them `reviewer-N`).
pub fn label_merge_prompt(text: &str, labels: &[(String, String)]) -> String {
    let mut out = text.to_string();
    for (i, (label, _)) in labels.iter().enumerate() {
        let escaped = super::xml::escape_attr(label);
        out = out.replacen(
            &format!("label=\"reviewer-{}\"", i + 1),
            &format!("label=\"{escaped}\""),
            1,
        );
    }
    out
}

/// The `<review_panel>` block of a merge prompt: every member of the group
/// with its outcome (the ids of its findings, clean, no report and why, a
/// fallback used, a report left out), and the accounting rule.
pub fn panel_section(tallies: &[Tally], inputs: &MergeInputs) -> String {
    let included = |run_id: &str| inputs.labels.iter().any(|(_, id)| id == run_id);
    let omitted = |run_id: &str| inputs.omitted.iter().any(|id| id == run_id);
    let reported = tallies
        .iter()
        .filter(|t| included(&t.run_id) || omitted(&t.run_id))
        .count();
    let mut out = format!("{reported} of {} reviewers reported.\n", tallies.len());
    for tally in tallies {
        let ids: Vec<String> = inputs
            .sources
            .iter()
            .filter(|s| s.label == tally.label)
            .map(|s| format!("`{}`", s.id))
            .collect();
        let outcome = if omitted(&tally.run_id) {
            "reported, but its report is too large and is not below".to_string()
        } else if !included(&tally.run_id) {
            format!("no report ({})", tally.status)
        } else if ids.is_empty() {
            "reported, clean (no blocking findings)".to_string()
        } else {
            let noun = if ids.len() == 1 {
                "finding"
            } else {
                "findings"
            };
            format!("reported {} {noun}: {}", ids.len(), ids.join(", "))
        };
        out.push_str(&format!("\n- `{}`: {outcome}", tally.label));
        if let Some(from) = &tally.fallback_from {
            out.push_str(&format!(" (fallback for `{from}`)"));
        }
    }
    out.push_str(if inputs.sources.is_empty() {
        "\n\nNo reviewer reported a blocking finding, so your report has no `blocking` \
         findings, no `sources` and no `dropped`."
    } else {
        "\n\nEach blocking finding in the reports carries its `id`, listed above. Every id \
         must appear exactly once in your report: in one finding's `sources`, or as a `source` \
         in `dropped` with the reason. A report that misses, repeats or invents an id is \
         refused. Leave `raisedBy` out; it is filled in from `sources`."
    });
    super::xml::block("review_panel", &out)
}

/// Decide and plan a group's merge run in ONE transaction: inside
/// `plan_factory_run`, check the group is unresolved, every member settled
/// with two or more valid reports and no worker run is active on the task
/// (D35), then insert the queued `merge_review` run (no leases, no worker
/// slot, status and budget gates) and the `review_group_merging` note
/// naming it, with the members' tallies. A concurrent caller waits on the
/// transaction and then finds the group resolved.
pub fn start_group_merge(
    db: &Database,
    group: &ReviewGroup,
    role: &ResolvedRole,
    agent: RecipeAgent,
    deadline_at: Option<String>,
) -> Result<MergeStart> {
    let merge_run_id = uuid::Uuid::new_v4().to_string();
    let outcome = db.plan_factory_run(
        &group.factory_id,
        group.task_id.as_deref(),
        |factory, _task| {
            if db.factory_run_note_exists(&group.group_id, REVIEW_GROUP_MERGING)?
                || db.factory_run_note_exists(&group.group_id, REVIEW_GROUP_RESOLVED)?
            {
                return Err(Gate::AlreadyResolved);
            }
            let mut valid = Vec::new();
            for id in &group.members {
                match db.get_factory_run(id)? {
                    Some(run) if is_unsettled(&run) => return Err(Gate::NotReady),
                    Some(run) if is_valid_report(&run) => valid.push(run),
                    _ => {}
                }
            }
            if valid.len() < 2 {
                return Err(Gate::NotReady);
            }
            if let Some(task_id) = group.task_id.as_deref()
                && super::orchestration::active_worker_run(db, task_id)
                    .map_err(Gate::Factory)?
                    .is_some()
            {
                return Err(Gate::NotReady);
            }
            let tallies = member_tallies(db, group).map_err(Gate::Factory)?;
            let inputs = merge_inputs(&valid, &tallies);
            let data = serde_json::json!({
                "group_id": group.group_id,
                "role_id": group.role_id,
                "members": group.members,
                "merge_run_id": merge_run_id,
                "labels": inputs.labels,
                "omitted": inputs.omitted,
                "sources": inputs.sources,
                "tallies": tallies,
            });
            db.insert_factory_note_in_open_tx(
                &factory.id,
                group.task_id.as_deref(),
                &group.group_id,
                REVIEW_GROUP_MERGING,
                "Merging the review group's reports",
                &data,
            )?;
            Ok(RunPlan {
                run: FactoryRun {
                    id: merge_run_id.clone(),
                    factory_id: factory.id.clone(),
                    task_id: group.task_id.clone(),
                    role: role.id.clone(),
                    role_kind: RoleKind::MergeReview,
                    parent_run_id: None,
                    workspace_id: None,
                    chat_session_id: None,
                    backend_id: agent.backend_id.clone(),
                    model: agent.model.clone(),
                    effort: agent.effort.clone(),
                    permission: Some(super::orchestration::clamp_role_level(
                        RoleKind::MergeReview,
                        &role.permission,
                    )),
                    status: RunStatus::Queued,
                    choice_reason: Some(format!("merge of {}", group.group_id)),
                    deadline_at: deadline_at.clone(),
                    report: None,
                    error: None,
                    started_at: None,
                    finished_at: None,
                    created_at: String::new(),
                    last_activity_at: None,
                },
                leases: Vec::new(),
                gate: true,
                count_capacity: false,
                stage_move: None,
                require_deps_done: false,
            })
        },
    );
    match outcome {
        Ok(PlanRunOutcome::Planned(run)) => Ok(MergeStart::Started(run)),
        Ok(PlanRunOutcome::Refused(decision)) => Ok(MergeStart::Refused(decision)),
        Ok(PlanRunOutcome::FactoryNotFound) => Err(FactoryError::NotFound {
            what: "factory",
            id: group.factory_id.clone(),
        }),
        Ok(PlanRunOutcome::TaskNotFound) => Err(FactoryError::NotFound {
            what: "task",
            id: group.task_id.clone().unwrap_or_default(),
        }),
        // A merge run takes no leases and no dependencies.
        Ok(other) => Err(FactoryError::Invalid(format!(
            "unexpected merge plan outcome: {other:?}"
        ))),
        Err(Gate::AlreadyResolved) => Ok(MergeStart::AlreadyResolved),
        Err(Gate::NotReady) => Ok(MergeStart::NotReady),
        Err(Gate::Db(e)) => Err(e.into()),
        Err(Gate::Factory(e)) => Err(e),
    }
}

/// Whether a refused merge should resolve the group now (budget: it will
/// not change on its own) or wait (the factory is paused).
pub fn refusal_is_final(decision: &SpawnDecision) -> bool {
    decision.blocked_by == Some(SpawnBlock::OverBudget)
}

fn severity(verdict: ReviewVerdict) -> u8 {
    match verdict {
        ReviewVerdict::Approve => 0,
        ReviewVerdict::ChangesRequested => 1,
    }
}

/// What one review-group run does to the task's latest verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerdictEffect {
    /// Nothing (not the group's newest run, or no result yet).
    Keep,
    /// This is the latest verdict.
    Set(ReviewVerdict),
    /// The round produced no result: no earlier round's verdict stands.
    Clear,
}

/// The effect each run of a review group has on the task's latest verdict:
/// the group's result on its newest run, `Keep` on the others. The result
/// is the completed merge run's verdict; with no completed merge (pending,
/// failed, timed out, refused), the WORST verdict among the members' valid
/// reports, so one reviewer's approval never hides another's requested
/// changes. A group that failed (no valid report) clears the verdict. Runs
/// outside groups are absent.
pub fn verdict_overrides(
    index: &GroupIndex,
    runs: &[FactoryRun],
) -> HashMap<String, VerdictEffect> {
    let position: HashMap<&str, usize> = runs
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();
    let mut out = HashMap::new();
    for group in &index.groups {
        let merge_id = index
            .merging
            .get(&group.group_id)
            .and_then(|d| d.get("merge_run_id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let mut ids: Vec<String> = group.members.clone();
        ids.extend(merge_id.clone());
        let verdict_of = |id: &str| {
            position
                .get(id)
                .map(|&i| &runs[i])
                .filter(|r| r.status == RunStatus::Completed)
                .and_then(report_of)
                .map(|r| r.verdict)
        };
        let merged = merge_id.as_deref().and_then(verdict_of);
        let verdict = merged.or_else(|| {
            group
                .members
                .iter()
                .filter_map(|m| verdict_of(m))
                .max_by_key(|v| severity(*v))
        });
        let anchor = ids
            .iter()
            .filter_map(|id| position.get(id.as_str()).map(|&i| (i, id)))
            .max_by_key(|(i, _)| *i)
            .map(|(_, id)| id.clone());
        let failed = index
            .resolved
            .get(&group.group_id)
            .and_then(|d| d.get("outcome"))
            .and_then(|v| v.as_str())
            == Some("failed");
        let effect = match verdict {
            Some(v) => VerdictEffect::Set(v),
            None if failed => VerdictEffect::Clear,
            None => VerdictEffect::Keep,
        };
        for id in ids {
            let value = if Some(&id) == anchor.as_ref() {
                effect
            } else {
                VerdictEffect::Keep
            };
            out.insert(id, value);
        }
    }
    out
}

#[cfg(test)]
mod tests;
