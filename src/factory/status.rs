//! The compact status snapshot a lead reads after a context reset, and
//! workspace membership for the sidebar and guards.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use crate::db::Database;
use crate::model::{
    DONE_COLUMN_LIMIT, EventLine, FactoryEvent, FactoryMembership, FactoryRun,
    FactoryStatusSnapshot, FactoryTask, OWNER_ACTION_LIMIT, ReviewVerdict, ReviewerReport,
    RoleKind, RunStatus, RunSummary, StageColumn, StallCause, TaskStage, TaskSummary,
};

use super::approval::{TaskApproval, round_states};
use super::runs::is_overdue;
use super::stall::{StallContext, StallInputs};
use super::{FactoryError, Result, one_line, parse_time};

/// How many recent decisions the snapshot carries.
pub const SNAPSHOT_DECISIONS: u32 = 10;
/// Longest one-line summary in the snapshot, in characters.
const SUMMARY_CHARS: usize = 160;

fn line(e: FactoryEvent) -> EventLine {
    EventLine {
        event_id: e.id,
        seq: e.seq,
        task_id: e.task_id,
        summary: one_line(&e.body, SUMMARY_CHARS),
        created_at: e.created_at,
    }
}

fn is_unsettled(run: &FactoryRun) -> bool {
    matches!(
        run.status,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

/// Per-task facts derived from its runs.
#[derive(Default)]
struct RunFacts {
    fix_rounds: i64,
    active: bool,
    /// Verdict of the newest completed review or merge-review run.
    verdict: Option<ReviewVerdict>,
}

/// `overrides`: the verdict each review-group run contributes (the group's
/// result on its newest run, nothing on the others).
fn run_facts<'a>(
    runs: &'a [FactoryRun],
    overrides: &HashMap<String, super::review_merge::VerdictEffect>,
) -> HashMap<&'a str, RunFacts> {
    let mut facts: HashMap<&str, RunFacts> = HashMap::new();
    // `runs` is oldest first, so a later verdict overwrites an earlier one.
    for run in runs {
        let Some(task_id) = run.task_id.as_deref() else {
            continue;
        };
        let f = facts.entry(task_id).or_default();
        if run.role_kind == RoleKind::Fix {
            f.fix_rounds += 1;
        }
        if is_unsettled(run) {
            f.active = true;
        }
        if let Some(effect) = overrides.get(&run.id) {
            match effect {
                super::review_merge::VerdictEffect::Set(v) => f.verdict = Some(*v),
                super::review_merge::VerdictEffect::Clear => f.verdict = None,
                super::review_merge::VerdictEffect::Keep => {}
            }
        } else if matches!(run.role_kind, RoleKind::Review | RoleKind::MergeReview)
            && run.status == RunStatus::Completed
            && let Some(verdict) = run
                .report
                .as_ref()
                .and_then(|r| serde_json::from_value::<ReviewerReport>(r.clone()).ok())
                .map(|r| r.verdict)
        {
            f.verdict = Some(verdict);
        }
    }
    facts
}

/// The owner's side of a task awaiting approval (D32, D38).
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct ApprovalFacts {
    /// The oldest open owner action of the task's current round. Completing
    /// it approves the task.
    pub pending_action_id: Option<i64>,
    /// The change request, in full, while it is the round's answer
    /// (nothing open, no completion after it).
    pub changes_requested: Option<String>,
    /// Whether that is another account's, not the owner's (D101).
    pub changes_requested_by_someone_else: bool,
}

/// [`ApprovalFacts`] for every `awaiting_approval` task with either fact,
/// from one pass over the factory's events (`approval::round_states`).
pub(crate) fn approval_facts(
    db: &Database,
    factory_id: &str,
    tasks: &[FactoryTask],
) -> Result<HashMap<String, ApprovalFacts>> {
    if !tasks.iter().any(|t| t.stage == TaskStage::AwaitingApproval) {
        return Ok(HashMap::new());
    }
    let mut rounds = round_states(db, factory_id)?;
    let mut out = HashMap::new();
    for task in tasks
        .iter()
        .filter(|t| t.stage == TaskStage::AwaitingApproval)
    {
        let Some(round) = rounds.remove(&task.id) else {
            continue;
        };
        let facts = match round.approval() {
            TaskApproval::Pending(open) => ApprovalFacts {
                pending_action_id: open.first().copied(),
                ..Default::default()
            },
            TaskApproval::ChangesRequested { .. } => ApprovalFacts {
                pending_action_id: None,
                changes_requested: round.change_request.map(|(_, note)| note),
                changes_requested_by_someone_else: round.change_request_by_someone_else,
            },
            TaskApproval::Approved | TaskApproval::NotRequested => continue,
        };
        out.insert(task.id.clone(), facts);
    }
    Ok(out)
}

/// Tasks with an open approval action, by task id; see [`approval_facts`].
pub(crate) fn pending_approvals(
    db: &Database,
    factory_id: &str,
    tasks: &[FactoryTask],
) -> Result<HashMap<String, i64>> {
    Ok(approval_facts(db, factory_id, tasks)?
        .into_iter()
        .filter_map(|(task, f)| f.pending_action_id.map(|id| (task, id)))
        .collect())
}

/// [`factory_status_at`] now.
pub fn factory_status(db: &Database, factory_id: &str) -> Result<FactoryStatusSnapshot> {
    factory_status_at(db, factory_id, Utc::now())
}

/// [`factory_status_with`] with the silence threshold from the app
/// settings and no live-session facts (nothing counts as steerable, and
/// the lead never counts as silent).
pub fn factory_status_at(
    db: &Database,
    factory_id: &str,
    now: DateTime<Utc>,
) -> Result<FactoryStatusSnapshot> {
    factory_status_with(db, factory_id, now, &StallInputs::from_settings(db)?)
}

/// Everything a lead needs after a context reset: every stage with its
/// tasks (blocked flag, unmet dependencies, links, fix rounds, latest
/// review verdict, stalled flag) and total, active runs with role, agent,
/// status, age and overdue flag, open owner actions, the last
/// [`SNAPSHOT_DECISIONS`] decisions, spend and capacity. Ids and one-line
/// summaries only: no specs, no report bodies. The `done` column lists the
/// newest [`DONE_COLUMN_LIMIT`] tasks; owner actions the newest
/// [`OWNER_ACTION_LIMIT`]. Each task carries its stall (`stall.rs`), each
/// running run its silence, judged with `inputs`.
pub fn factory_status_with(
    db: &Database,
    factory_id: &str,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Result<FactoryStatusSnapshot> {
    let factory = db
        .get_factory(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))?;
    let tasks = db.list_factory_tasks(factory_id)?;
    let runs = db.list_factory_runs(factory_id)?;
    let groups = super::review_merge::GroupIndex::load(db, factory_id)?;
    let overrides = super::review_merge::verdict_overrides(&groups, &runs);
    let facts = run_facts(&runs, &overrides);
    let open = db.list_open_factory_owner_actions(factory_id)?;
    let approvals = approval_facts(db, factory_id, &tasks)?;
    let (mut stalls, lead_stall) =
        super::stall::gather(db, &factory, &tasks, &runs, &open, &approvals, inputs, now)?;
    let loops = super::review_rounds::factory_loops(db, &factory.recipe, &tasks, &open)?;
    let ctx = StallContext {
        factory_status: factory.status,
        inputs,
        now,
    };
    // A loop that waits on the owner is a stall on the owner whether or not
    // its ask is open (one closed by hand is asked again by the sweep).
    for t in &tasks {
        if let Some(round) = loops.get(&t.id).and_then(|l| l.waiting_round())
            && t.stage != TaskStage::Done
            && stalls
                .get(&t.id)
                .is_none_or(|s| s.cause != StallCause::WaitingOnOwner)
        {
            let since = round.resolved_at.as_deref().unwrap_or(&t.updated_at);
            stalls.insert(
                t.id.clone(),
                super::stall::waiting_on_review_loop(since, round.ask_action_id, &ctx),
            );
        }
    }
    let lead_busy = super::stall::lead_mid_turn(&runs, inputs);
    let none = RunFacts::default();
    let stage_of: HashMap<&str, TaskStage> =
        tasks.iter().map(|t| (t.id.as_str(), t.stage)).collect();
    let stages = TaskStage::ALL
        .iter()
        .map(|&stage| {
            let mut in_stage: Vec<_> = tasks.iter().filter(|t| t.stage == stage).collect();
            let total = in_stage.len();
            if stage == TaskStage::Done {
                in_stage.sort_by(|a, b| {
                    let key = |t: &crate::model::FactoryTask| parse_time(&t.updated_at);
                    key(b).cmp(&key(a)).then_with(|| b.id.cmp(&a.id))
                });
                in_stage.truncate(DONE_COLUMN_LIMIT);
            }
            let tasks = in_stage
                .into_iter()
                .map(|t| {
                    let f = facts.get(t.id.as_str()).unwrap_or(&none);
                    let stall = stalls.remove(&t.id);
                    // The old rule, kept for older readers, or a stall
                    // that means nobody is making progress. A mid-turn lead
                    // is handling the task (the `no_run` exception).
                    let stalled = (matches!(t.stage, TaskStage::InFlight | TaskStage::InReview)
                        && !f.active
                        && !lead_busy)
                        || stall.as_ref().is_some_and(|s| {
                            matches!(s.cause, StallCause::NoRun | StallCause::RunSilent)
                        });
                    TaskSummary {
                        id: t.id.clone(),
                        title: one_line(&t.title, SUMMARY_CHARS),
                        risk: t.risk,
                        blocked: t.blocked_reason.is_some(),
                        blocked_reason: t
                            .blocked_reason
                            .as_deref()
                            .map(|r| one_line(r, SUMMARY_CHARS)),
                        workspace_id: t.workspace_id.clone(),
                        issue_number: t.issue_number,
                        issue_url: t.issue_url.clone(),
                        pr_number: t.pr_number,
                        pr_url: t.pr_url.clone(),
                        waiting_on: t
                            .depends_on
                            .iter()
                            .filter(|d| stage_of.get(d.as_str()) != Some(&TaskStage::Done))
                            .cloned()
                            .collect(),
                        fix_rounds: f.fix_rounds,
                        latest_review_verdict: f.verdict,
                        stalled,
                        pending_approval_action_id: approvals
                            .get(&t.id)
                            .and_then(|a| a.pending_action_id),
                        changes_requested: approvals
                            .get(&t.id)
                            .and_then(|a| a.changes_requested.clone()),
                        changes_requested_by_someone_else: approvals
                            .get(&t.id)
                            .is_some_and(|a| a.changes_requested_by_someone_else),
                        stall,
                        review_round: loops.get(&t.id).and_then(|l| l.round_number()),
                        review_loop_state: loops.get(&t.id).and_then(|l| l.state()),
                    }
                })
                .collect();
            StageColumn {
                stage,
                tasks,
                total,
            }
        })
        .collect();
    let active_runs = runs
        .into_iter()
        .filter(is_unsettled)
        .map(|r| {
            let since = r.started_at.as_deref().unwrap_or(&r.created_at);
            let age_seconds = parse_time(since)
                .map(|t| (now - t).num_seconds().max(0))
                .unwrap_or(0);
            RunSummary {
                overdue: is_overdue(&r, now),
                last_activity_at: Some(super::stall::effective_activity_stamp(&r, inputs)),
                silent_seconds: super::stall::silent_seconds_with(&r, now, inputs),
                silent: super::stall::silence(&r, &ctx).is_some(),
                id: r.id,
                task_id: r.task_id,
                role: r.role,
                role_kind: r.role_kind,
                backend_id: r.backend_id,
                model: r.model,
                status: r.status,
                workspace_id: r.workspace_id,
                chat_session_id: r.chat_session_id,
                age_seconds,
                deadline_at: r.deadline_at,
            }
        })
        .collect();
    let open_owner_actions_total = open.len();
    let open_owner_actions = open
        .into_iter()
        .rev()
        .take(OWNER_ACTION_LIMIT)
        .map(line)
        .collect();
    let recent_decisions = db
        .list_recent_factory_decisions(factory_id, SNAPSHOT_DECISIONS)?
        .into_iter()
        .map(line)
        .collect();
    let spend = db
        .factory_spawn_decision(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))?;
    // An ended factory sends no wakes, so none is held.
    let lead_wakes_held = matches!(
        factory.status,
        crate::model::FactoryStatus::Active | crate::model::FactoryStatus::Paused
    ) && super::lead_hold::wakes_held(db, &factory.id)?;
    let budget_wakes_held = super::budget_hold::holds(&factory, &spend).is_some();
    let pause_reason = if factory.status == crate::model::FactoryStatus::Paused {
        super::starter::pause_reason(db, &factory.id)?
    } else {
        None
    };
    Ok(FactoryStatusSnapshot {
        pause_reason,
        lead_stall,
        silence_threshold_seconds: inputs.silence_threshold_seconds,
        never_started: factory.status == crate::model::FactoryStatus::Paused
            && super::lead::never_started(db, &factory.id)?,
        lead_wakes_held,
        budget_wakes_held,
        factory_id: factory.id,
        name: factory.name,
        status: factory.status,
        lead_workspace_id: factory.lead_workspace_id,
        lead_session_id: factory.lead_session_id,
        stages,
        active_runs,
        open_owner_actions,
        open_owner_actions_total,
        recent_decisions,
        spend,
        pending_requests: Vec::new(),
        delivery_mode: factory.delivery_mode,
        integration_branch: factory.integration_branch,
        pr_number: factory.pr_number,
        pr_url: factory.pr_url,
    })
}

/// The factory `workspace_id` leads, or the factory and task it works for,
/// with the factory's status.
pub fn factory_for_workspace(
    db: &Database,
    workspace_id: &str,
) -> Result<Option<FactoryMembership>> {
    Ok(db.factory_membership_for_workspace(workspace_id)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::journal::{add_owner_action, complete_owner_action, record_decision};
    use crate::factory::runs::{PlanRun, RunOutcome, mark_running, plan_run, settle_run};
    use crate::factory::state::{archive_factory, link_issue, link_pr, pause_factory, set_blocked};
    use crate::factory::test_support::*;
    use crate::model::{FactoryEventKind, MembershipRole};

    const APPROVE: &str =
        r#"{"verdict":"approve","blocking":[],"nits":[],"risksChecked":[],"summary":"ok"}"#;
    const CHANGES: &str = r#"{"verdict":"changes_requested","blocking":[],"nits":[],"risksChecked":[],"summary":"no"}"#;
    const WORKER: &str = r#"{"status":"completed","prUrl":null,"branch":"b","checks":[],"decisions":[],"unverified":[],"summary":"done"}"#;

    fn done(report: &str) -> RunOutcome {
        RunOutcome::Completed {
            report: Some(serde_json::from_str(report).unwrap()),
        }
    }

    fn task_in<'a>(s: &'a FactoryStatusSnapshot, id: &str) -> &'a TaskSummary {
        s.stages
            .iter()
            .flat_map(|c| &c.tasks)
            .find(|t| t.id == id)
            .unwrap()
    }

    #[test]
    fn the_snapshot_carries_the_board_runs_actions_decisions_and_spend() {
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "first line\nsecond line of the title");
        let b = add_task_with(&db, &f, "b", &[&a.id], &[]);
        set_blocked(&db, &b.id, "needs owner\nmore").unwrap();
        link_issue(&db, &a.id, Some(3), Some("i")).unwrap();
        link_pr(&db, &a.id, Some(4), Some("p")).unwrap();
        let run = plan_run(
            &db,
            PlanRun {
                deadline_at: Some((Utc::now() + chrono::Duration::seconds(60)).to_rfc3339()),
                ..plan(&f, Some(&a), crate::model::RoleKind::Implement)
            },
        )
        .unwrap();
        mark_running(&db, &run.id, "w1", "s1").unwrap();
        db.upsert_turn_usage(&usage("m1", "s1", Some(1.25)))
            .unwrap();
        let open_action = add_owner_action(&db, &f.id, Some(&a.id), "approve PR").unwrap();
        let closed = add_owner_action(&db, &f.id, None, "closed").unwrap();
        complete_owner_action(&db, &f.id, closed.id, "").unwrap();
        for i in 1..=12 {
            record_decision(&db, &f.id, None, &format!("decision {i}\ndetails")).unwrap();
        }
        // Far more events than the default page: the open action must not drop off.
        for _ in 0..600 {
            db.insert_factory_event(&f.id, None, None, FactoryEventKind::Note, "n", None)
                .unwrap();
        }

        let started = parse_time(
            &db.get_factory_run(&run.id)
                .unwrap()
                .unwrap()
                .started_at
                .unwrap(),
        )
        .unwrap();
        let now = started + chrono::Duration::seconds(90);
        let s = factory_status_at(&db, &f.id, now).unwrap();

        assert_eq!((s.factory_id.as_str(), s.status), (f.id.as_str(), f.status));
        assert_eq!(
            s.stages.iter().map(|c| c.stage).collect::<Vec<_>>(),
            TaskStage::ALL
        );
        let backlog = &s.stages[0];
        assert_eq!(backlog.total, 1);
        assert_eq!(
            (
                backlog.tasks[0].blocked,
                backlog.tasks[0].blocked_reason.as_deref()
            ),
            (true, Some("needs owner"))
        );
        assert_eq!(backlog.tasks[0].waiting_on, std::slice::from_ref(&a.id));
        let ta = &s.stages[1].tasks[0];
        assert_eq!(ta.title, "first line");
        assert_eq!(
            (
                ta.issue_number,
                ta.issue_url.as_deref(),
                ta.pr_number,
                ta.pr_url.as_deref()
            ),
            (Some(3), Some("i"), Some(4), Some("p"))
        );
        assert_eq!(
            (ta.blocked, ta.workspace_id.as_deref(), ta.stalled),
            (false, Some("w1"), false)
        );

        assert_eq!(s.active_runs.len(), 1);
        let r = &s.active_runs[0];
        assert_eq!(
            (r.id.as_str(), r.status),
            (run.id.as_str(), RunStatus::Running)
        );
        assert_eq!(r.age_seconds, 90);
        assert!(r.overdue);
        assert!(!factory_status_at(&db, &f.id, started).unwrap().active_runs[0].overdue);

        assert_eq!(s.open_owner_actions_total, 1);
        assert_eq!(s.open_owner_actions[0].event_id, open_action.id);
        assert_eq!(
            s.open_owner_actions[0].task_id.as_deref(),
            Some(a.id.as_str())
        );
        let seqs: Vec<_> = s.recent_decisions.iter().map(|d| d.seq.unwrap()).collect();
        assert_eq!(seqs, (3..=12).collect::<Vec<_>>());
        assert_eq!(s.recent_decisions[9].summary, "decision 12");

        assert_eq!(
            (
                s.spend.spent_usd,
                s.spend.active_workers,
                s.spend.capacity_left
            ),
            (1.25, 1, 1)
        );
        // Compact: no spec or report text anywhere.
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("details") && !text.contains("second line"));
    }

    #[test]
    fn a_factory_with_no_tasks_has_every_column_empty() {
        let (db, f) = db_with_factory();
        let s = factory_status(&db, &f.id).unwrap();
        assert_eq!(s.stages.len(), TaskStage::ALL.len());
        assert!(s.stages.iter().all(|c| c.tasks.is_empty() && c.total == 0));
        assert!(s.active_runs.is_empty() && s.open_owner_actions.is_empty());
        assert_eq!(s.open_owner_actions_total, 0);
        assert_eq!(s.spend.capacity_left, f.max_workers);
    }

    #[test]
    fn settled_runs_give_fix_rounds_and_the_newest_verdict_and_leave_a_stalled_task() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let i = plan_ok(&db, &f, Some(&t), crate::model::RoleKind::Implement);
        settle_run(&db, &i.id, done(WORKER)).unwrap();
        let r1 = plan_ok(&db, &f, Some(&t), crate::model::RoleKind::Review);
        settle_run(&db, &r1.id, done(CHANGES)).unwrap();
        let fix = plan_ok(&db, &f, Some(&t), crate::model::RoleKind::Fix);
        settle_run(&db, &fix.id, done(WORKER)).unwrap();
        let r2 = plan_ok(&db, &f, Some(&t), crate::model::RoleKind::Review);
        settle_run(&db, &r2.id, done(APPROVE)).unwrap();
        // A newer review that failed has no verdict and does not hide the last one.
        let r3 = plan_ok(&db, &f, Some(&t), crate::model::RoleKind::Review);
        settle_run(&db, &r3.id, RunOutcome::TimedOut).unwrap();

        let s = factory_status(&db, &f.id).unwrap();
        assert!(s.active_runs.is_empty());
        let summary = task_in(&s, &t.id);
        assert_eq!(
            db.get_factory_task(&t.id).unwrap().unwrap().stage,
            TaskStage::InReview
        );
        assert_eq!(summary.fix_rounds, 1);
        assert_eq!(summary.latest_review_verdict, Some(ReviewVerdict::Approve));
        // In review with nothing running: stalled.
        assert!(summary.stalled);
        // Backlog and awaiting-approval cards are never stalled.
        let idle = add_task(&db, &f, "idle");
        assert!(!task_in(&factory_status(&db, &f.id).unwrap(), &idle.id).stalled);
    }

    #[test]
    fn the_done_column_lists_the_newest_fifty_and_counts_all() {
        let (db, f) = db_with_factory();
        let mut ids = Vec::new();
        for i in 0..55 {
            let t = add_task(&db, &f, &format!("t{i}"));
            db.conn()
                .execute(
                    "UPDATE factory_tasks SET stage = 'done', updated_at = ?2 WHERE id = ?1",
                    [t.id.clone(), format!("2026-11-25T00:00:{i:02}Z")],
                )
                .unwrap();
            ids.push(t.id);
        }
        let s = factory_status(&db, &f.id).unwrap();
        let done_col = s
            .stages
            .iter()
            .find(|c| c.stage == TaskStage::Done)
            .unwrap();
        assert_eq!(done_col.total, 55);
        let listed: Vec<_> = done_col.tasks.iter().map(|t| t.id.clone()).collect();
        let want: Vec<_> = ids.iter().rev().take(DONE_COLUMN_LIMIT).cloned().collect();
        assert_eq!(listed, want);
    }

    #[test]
    fn open_owner_actions_list_the_newest_hundred_and_count_all() {
        let (db, f) = db_with_factory();
        let ids: Vec<i64> = (0..105)
            .map(|i| {
                add_owner_action(&db, &f.id, None, &format!("a{i}"))
                    .unwrap()
                    .id
            })
            .collect();
        let s = factory_status(&db, &f.id).unwrap();
        assert_eq!(s.open_owner_actions_total, 105);
        let listed: Vec<i64> = s.open_owner_actions.iter().map(|a| a.event_id).collect();
        let want: Vec<i64> = ids.iter().rev().take(OWNER_ACTION_LIMIT).copied().collect();
        assert_eq!(listed, want);
    }

    #[test]
    fn a_long_line_is_cut_on_a_character_boundary() {
        let long = "é".repeat(300);
        let cut = crate::factory::one_line(&long, 160);
        assert_eq!(cut.chars().count(), 160);
        assert!(cut.ends_with('…'));
    }

    fn pending(db: &Database, f: &crate::model::Factory, task: &str) -> Option<i64> {
        task_in(&factory_status(db, &f.id).unwrap(), task).pending_approval_action_id
    }

    fn to_awaiting(db: &Database, task: &str) {
        crate::factory::state::move_task(db, task, TaskStage::InReview, None).unwrap();
        crate::factory::state::move_task(db, task, TaskStage::AwaitingApproval, None).unwrap();
    }

    #[test]
    fn the_pending_approval_is_the_oldest_open_task_action_since_the_latest_move() {
        use crate::factory::state::move_task;
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        move_task(&db, &a.id, TaskStage::InFlight, None).unwrap();
        // Opened before the task reached awaiting_approval: never counts.
        let early = add_owner_action(&db, &f.id, Some(&a.id), "early").unwrap();
        assert_eq!(pending(&db, &f, &a.id), None, "not awaiting approval yet");
        to_awaiting(&db, &a.id);
        assert_eq!(
            pending(&db, &f, &a.id),
            None,
            "an action from before the move"
        );
        add_owner_action(&db, &f.id, None, "untagged").unwrap();
        add_owner_action(&db, &f.id, Some(&b.id), "other task").unwrap();
        assert_eq!(pending(&db, &f, &a.id), None, "untagged or another task's");

        let x1 = add_owner_action(&db, &f.id, Some(&a.id), "approve a").unwrap();
        let x2 = add_owner_action(&db, &f.id, Some(&a.id), "approve a again").unwrap();
        assert_eq!(pending(&db, &f, &a.id), Some(x1.id), "the oldest open one");
        complete_owner_action(&db, &f.id, x1.id, "").unwrap();
        assert_eq!(
            pending(&db, &f, &a.id),
            Some(x2.id),
            "a completed one drops out"
        );
        complete_owner_action(&db, &f.id, x2.id, "").unwrap();
        assert_eq!(pending(&db, &f, &a.id), None);
        assert!(
            pending(&db, &f, &b.id).is_none(),
            "a backlog task never has one"
        );

        // Sent back to work and returned: only actions after the new move count.
        move_task(&db, &a.id, TaskStage::InFlight, None).unwrap();
        let between = add_owner_action(&db, &f.id, Some(&a.id), "between").unwrap();
        assert_eq!(pending(&db, &f, &a.id), None, "in flight");
        to_awaiting(&db, &a.id);
        assert_eq!(
            pending(&db, &f, &a.id),
            None,
            "opened before the latest move"
        );
        let z = add_owner_action(&db, &f.id, Some(&a.id), "approve a, round 2").unwrap();
        // A long log after it must not hide it.
        for _ in 0..600 {
            db.insert_factory_event(&f.id, None, None, FactoryEventKind::Note, "n", None)
                .unwrap();
        }
        assert_eq!(pending(&db, &f, &a.id), Some(z.id));
        assert!(early.id < between.id && between.id < z.id);
    }

    #[test]
    fn a_change_request_shows_until_the_task_moves_and_only_since_the_latest_move() {
        use crate::factory::owner_review::request_task_changes;
        use crate::factory::state::move_task;
        let (db, f) = db_with_factory();
        let a = add_task(&db, &f, "a");
        move_task(&db, &a.id, TaskStage::InFlight, None).unwrap();
        to_awaiting(&db, &a.id);
        let changes = |db: &Database| {
            task_in(&factory_status(db, &f.id).unwrap(), &a.id)
                .changes_requested
                .clone()
        };
        assert_eq!(changes(&db), None);
        request_task_changes(&db, &f.id, &a.id, "first\nmore").unwrap();
        request_task_changes(&db, &f.id, &a.id, "second").unwrap();
        assert_eq!(
            changes(&db).as_deref(),
            Some("second"),
            "the newest, one line"
        );
        // Back to work: gone. Returned: an old request does not come back.
        move_task(&db, &a.id, TaskStage::InFlight, None).unwrap();
        assert_eq!(changes(&db), None);
        to_awaiting(&db, &a.id);
        assert_eq!(changes(&db), None);
    }

    #[test]
    fn membership_names_the_lead_or_the_worker_task_and_the_status() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        crate::factory::state::attach_workspace(&db, &t.id, "w1").unwrap();
        pause_factory(&db, &f.id).unwrap();
        assert_eq!(
            factory_for_workspace(&db, "lead").unwrap(),
            Some(FactoryMembership {
                factory_id: f.id.clone(),
                status: crate::model::FactoryStatus::Paused,
                role: MembershipRole::Lead,
                task_id: None
            })
        );
        archive_factory(&db, &f.id).unwrap();
        assert_eq!(
            factory_for_workspace(&db, "w1").unwrap(),
            Some(FactoryMembership {
                factory_id: f.id.clone(),
                status: crate::model::FactoryStatus::Archived,
                role: MembershipRole::Worker,
                task_id: Some(t.id.clone())
            })
        );
        assert_eq!(factory_for_workspace(&db, "w2").unwrap(), None);
        assert!(matches!(
            factory_status(&db, "nope"),
            Err(FactoryError::NotFound { .. })
        ));
    }
}
