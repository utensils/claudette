use super::*;
use crate::factory::journal::{add_owner_action, complete_owner_action};
use crate::factory::owner_review::request_task_changes;
use crate::factory::recipe::default_recipe;
use crate::factory::runs::{PlanRun, RunOutcome, mark_running, plan_run, settle_run};
use crate::factory::state::{
    NewTask, create_task, move_task, move_task_for_agent, pause_factory, set_blocked, update_task,
};
use crate::factory::test_support::*;
use crate::model::{DeliveryMode, FactoryPermissions, RecipeAgent, RecipeRole, TaskRisk};

fn worker_done(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "status": "completed",
        "prUrl": null,
        "branch": "b",
        "checks": [],
        "decisions": [],
        "unverified": [],
        "summary": summary,
    })
}

fn worker_blocked() -> serde_json::Value {
    serde_json::json!({
        "status": "blocked",
        "prUrl": null,
        "branch": "b",
        "checks": [],
        "decisions": [],
        "unverified": [],
        "summary": "need credentials",
    })
}

fn review_report(verdict: &str, blocking: serde_json::Value, summary: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": verdict,
        "blocking": blocking,
        "nits": [],
        "risksChecked": [],
        "summary": summary,
    })
}

fn add_specced_task(
    db: &Database,
    f: &Factory,
    title: &str,
    risk: TaskRisk,
    depends_on: &[&str],
    hot_files: &[&str],
) -> FactoryTask {
    create_task(
        db,
        NewTask {
            factory_id: f.id.clone(),
            title: title.into(),
            spec: format!("Implement {title} with tests."),
            risk: Some(risk),
            depends_on: depends_on.iter().map(|s| (*s).into()).collect(),
            hot_files: hot_files.iter().map(|s| (*s).into()).collect(),
            ..NewTask::default()
        },
    )
    .unwrap()
}

fn set_factory_perms(
    db: &Database,
    f: &Factory,
    delivery_mode: DeliveryMode,
    permissions: FactoryPermissions,
) -> Factory {
    let mut updated = f.clone();
    updated.permissions = permissions;
    db.update_factory(&updated).unwrap();
    db.conn()
        .execute(
            "UPDATE factories SET delivery_mode = ?2, integration_branch = ?3 WHERE id = ?1",
            rusqlite::params![
                f.id,
                delivery_mode.as_str(),
                (delivery_mode == DeliveryMode::IntegrationBranch).then_some("factory/integ"),
            ],
        )
        .unwrap();
    db.get_factory(&f.id).unwrap().unwrap()
}

#[test]
fn role_resolution_prefers_explicit_then_risk_then_first() {
    let mut recipe = default_recipe();
    recipe.roles.push(RecipeRole {
        id: "review-panel".into(),
        kind: RoleKind::Review,
        agents: vec![RecipeAgent::default(), RecipeAgent::default()],
        ..RecipeRole::default()
    });
    let (db, mut f) = db_with_factory();
    f.recipe = recipe.clone();
    db.update_factory(&f).unwrap();

    let routine = add_specced_task(&db, &f, "ui tweak", TaskRisk::Routine, &[], &[]);
    let risky = add_specced_task(&db, &f, "auth change", TaskRisk::Risky, &[], &[]);

    assert_eq!(
        resolve_implement_role(&recipe, &routine).as_deref(),
        Some("implement-routine")
    );
    assert_eq!(
        resolve_implement_role(&recipe, &risky).as_deref(),
        Some("implement-risky")
    );
    assert_eq!(
        resolve_review_role(&recipe, &routine, None).as_deref(),
        Some("review")
    );
    assert_eq!(
        resolve_review_role(&recipe, &risky, None).as_deref(),
        Some("review-panel")
    );

    // Explicit override on task wins over risk default.
    let overridden = update_task(
        &db,
        &routine.id,
        crate::factory::state::TaskPatch {
            implement_role: Some(Some("implement-risky".into())),
            review_role: Some(Some("review-panel".into())),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        resolve_implement_role(&recipe, &overridden).as_deref(),
        Some("implement-risky")
    );
    assert_eq!(
        resolve_review_role(&recipe, &overridden, None).as_deref(),
        Some("review-panel")
    );
    // Prior round's role stays sticky on re-review.
    assert_eq!(
        resolve_review_role(&recipe, &overridden, Some("review")).as_deref(),
        Some("review")
    );
}

#[test]
fn convergence_outcome_reflects_auto_approve_and_delivery_mode() {
    let (db, f) = db_with_factory();
    assert_eq!(
        convergence_outcome(&f),
        ConvergenceOutcome::AskOwnerApproval
    );

    let f_pr = set_factory_perms(
        &db,
        &f,
        DeliveryMode::PerTaskPr,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
    );
    assert_eq!(
        convergence_outcome(&f_pr),
        ConvergenceOutcome::AutoApproveAndDone
    );

    let f_pr_merge = set_factory_perms(
        &db,
        &f,
        DeliveryMode::PerTaskPr,
        FactoryPermissions {
            auto_approve_tasks: true,
            merge_after_approval: true,
            ..Default::default()
        },
    );
    assert_eq!(
        convergence_outcome(&f_pr_merge),
        ConvergenceOutcome::AutoApproveForLeadMerge
    );

    let f_integ = set_factory_perms(
        &db,
        &f,
        DeliveryMode::IntegrationBranch,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
    );
    assert_eq!(
        convergence_outcome(&f_integ),
        ConvergenceOutcome::AutoApproveForLeadMerge
    );
}

#[test]
fn clean_implement_schedules_review_while_blocked_or_failed_wakes_lead() {
    let (db, f) = db_with_factory();
    let ok_task = add_specced_task(&db, &f, "clean", TaskRisk::Routine, &[], &[]);
    let blocked_task = add_specced_task(&db, &f, "stuck", TaskRisk::Routine, &[], &[]);

    let r1 = plan_ok(&db, &f, Some(&ok_task), RoleKind::Implement);
    mark_running(&db, &r1.id, "w1", "s1").unwrap();
    settle_run(
        &db,
        &r1.id,
        RunOutcome::Completed {
            report: Some(worker_done("all green")),
        },
    )
    .unwrap();

    let r2 = plan_ok(&db, &f, Some(&blocked_task), RoleKind::Implement);
    mark_running(&db, &r2.id, "w2", "s2").unwrap();
    settle_run(
        &db,
        &r2.id,
        RunOutcome::Completed {
            report: Some(worker_blocked()),
        },
    )
    .unwrap();

    let plan = plan_next_actions(&db, &f.id, true, false).unwrap();
    assert_eq!(plan.actions.len(), 1);
    assert!(matches!(
        &plan.actions[0],
        NextAction::SpawnReview { task_id, role_id, suppress_event_ids }
        if task_id == &ok_task.id && role_id == "review" && !suppress_event_ids.is_empty()
    ));
}

#[test]
fn backlog_scheduler_respects_spec_deps_hot_files_slots_and_lead_busy() {
    let (db, mut f) = db_with_factory();
    f.recipe = default_recipe();
    db.update_factory(&f).unwrap();
    // f.max_workers is 2 in test_support.
    let thin = add_task(&db, &f, "thin owner task"); // empty spec -> skipped
    let t1 = add_specced_task(&db, &f, "t1", TaskRisk::Routine, &[], &["src/a.rs"]);
    let t2_conflict = add_specced_task(&db, &f, "t2 conflict", TaskRisk::Risky, &[], &["src/a.rs"]);
    let t3_ok = add_specced_task(&db, &f, "t3 ok", TaskRisk::Risky, &[], &["src/b.rs"]);
    let t4_dep = add_specced_task(&db, &f, "t4 dep", TaskRisk::Routine, &[&t1.id], &[]);
    let t5_blocked = add_specced_task(&db, &f, "t5 blocked", TaskRisk::Routine, &[], &[]);
    set_blocked(&db, &t5_blocked.id, "waiting").unwrap();

    // While lead is mid-turn, no new backlog tasks are dispatched.
    assert!(
        plan_next_actions(&db, &f.id, true, false)
            .unwrap()
            .actions
            .is_empty()
    );

    // Once lead is idle, t1 and t3_ok fill the 2 worker slots (skipping thin, conflict, dep, blocked).
    let plan = plan_next_actions(&db, &f.id, false, false).unwrap();
    assert_eq!(
        plan.actions,
        vec![
            NextAction::DispatchBacklog {
                task_id: t1.id.clone(),
                role_id: "implement-routine".into(),
            },
            NextAction::DispatchBacklog {
                task_id: t3_ok.id.clone(),
                role_id: "implement-risky".into(),
            },
        ]
    );
    assert!(!thin.id.is_empty() && !t2_conflict.id.is_empty() && !t4_dep.id.is_empty());

    // Paused factory plans nothing.
    pause_factory(&db, &f.id).unwrap();
    assert!(
        plan_next_actions(&db, &f.id, false, false)
            .unwrap()
            .actions
            .is_empty()
    );
}

#[test]
fn non_loop_review_triggers_fix_with_priority_and_defers_when_slots_full() {
    let (db, f) = db_with_factory();
    // f.max_workers = 2
    let t_review = add_specced_task(&db, &f, "needs fix", TaskRisk::Routine, &[], &[]);
    let t_backlog = add_specced_task(&db, &f, "next up", TaskRisk::Routine, &[], &[]);

    let impl_run = plan_ok(&db, &f, Some(&t_review), RoleKind::Implement);
    mark_running(&db, &impl_run.id, "w1", "s1").unwrap();
    settle_run(
        &db,
        &impl_run.id,
        RunOutcome::Completed {
            report: Some(worker_done("done")),
        },
    )
    .unwrap();

    let rev = plan_ok(&db, &f, Some(&t_review), RoleKind::Review);
    mark_running(&db, &rev.id, "w1", "s-rev").unwrap();
    let finding = serde_json::json!([{
        "path": "src/a.rs", "line": 10, "scenario": "panics on empty", "fix": "handle empty"
    }]);
    settle_run(
        &db,
        &rev.id,
        RunOutcome::Completed {
            report: Some(review_report("changes_requested", finding, "1 issue")),
        },
    )
    .unwrap();

    // With 2 free slots: fix comes FIRST, then backlog fills the remaining slot.
    let adv = plan_next_actions(&db, &f.id, false, false).unwrap();
    assert_eq!(adv.actions.len(), 2);
    assert!(matches!(
        &adv.actions[0],
        NextAction::SpawnFix { task_id, parent_run_id, blocking_findings, .. }
        if task_id == &t_review.id && parent_run_id == &impl_run.id && blocking_findings.len() == 1
    ));
    assert!(matches!(
        &adv.actions[1],
        NextAction::DispatchBacklog { task_id, .. } if task_id == &t_backlog.id
    ));

    // Occupy both worker slots -> fix is deferred, NOT spawned, and its wake is still suppressed.
    let busy1 = add_specced_task(&db, &f, "b1", TaskRisk::Routine, &[], &[]);
    let busy2 = add_specced_task(&db, &f, "b2", TaskRisk::Routine, &[], &[]);
    let r_b1 = plan_ok(&db, &f, Some(&busy1), RoleKind::Implement);
    mark_running(&db, &r_b1.id, "w2", "sb1").unwrap();
    let r_b2 = plan_run(
        &db,
        PlanRun {
            task_id: Some(busy2.id.clone()),
            ..plan(&f, Some(&busy2), RoleKind::Implement)
        },
    )
    .unwrap();
    mark_running(&db, &r_b2.id, "w3", "sb2").unwrap();

    let full = plan_next_actions(&db, &f.id, false, false).unwrap();
    assert!(full.actions.is_empty());
    assert_eq!(full.deferred_suppressions.len(), 1);
    assert_eq!(full.deferred_suppressions[0].task_id, t_review.id);
}

fn auto_approve_factory(db: &Database, f: &Factory) -> Factory {
    set_factory_perms(
        db,
        f,
        DeliveryMode::IntegrationBranch,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
    )
}

/// A task walked to `awaiting_approval` by hand, as the lead's
/// `task_update` can: no run, no review, no state-machine note.
fn walked_to_awaiting(db: &Database, f: &Factory, title: &str) -> FactoryTask {
    let t = add_specced_task(db, f, title, TaskRisk::Routine, &[], &[]);
    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
    ] {
        move_task(db, &t.id, stage, None).unwrap();
    }
    t
}

fn agent_done(db: &Database, t: &FactoryTask) -> std::result::Result<TaskStage, &'static str> {
    move_task_for_agent(db, &t.id, TaskStage::Done, Some("merged"))
        .map(|t| t.stage)
        .map_err(|e| e.code())
}

/// The permission alone finishes nothing: the lead can walk a task to
/// `awaiting_approval` itself (no stage move before `done` asks for a
/// review), so the agent's move to `done` needs the state machine's
/// `auto_approved` note for that round, or the owner.
#[test]
fn auto_approve_does_not_let_an_agent_finish_a_task_no_review_passed() {
    let (db, f) = db_with_factory();
    let f = auto_approve_factory(&db, &f);
    let t = walked_to_awaiting(&db, &f, "never reviewed");
    assert!(db.list_factory_runs(&f.id).unwrap().is_empty());

    assert_eq!(agent_done(&db, &t), Err("approval_required"));
    assert_eq!(
        db.get_factory_task(&t.id).unwrap().unwrap().stage,
        TaskStage::AwaitingApproval
    );

    // The owner is still the way through: an approval of this round.
    let ask = add_owner_action(&db, &f.id, Some(&t.id), "approve").unwrap();
    complete_owner_action(&db, &f.id, ask.id, "ok").unwrap();
    assert_eq!(agent_done(&db, &t), Ok(TaskStage::Done));
}

#[test]
fn auto_approve_lets_an_agent_finish_the_round_the_state_machine_approved() {
    let (db, f) = db_with_factory();
    let f = auto_approve_factory(&db, &f);

    // What `advance_approved` does: the move, then the note.
    let t = walked_to_awaiting(&db, &f, "feature");
    assert!(record_auto_approved(&db, &f.id, &t.id, "round-1").unwrap());
    assert_eq!(agent_done(&db, &t), Ok(TaskStage::Done));

    // If the owner asked for changes on the round, it still refuses.
    let t2 = walked_to_awaiting(&db, &f, "feature 2");
    record_auto_approved(&db, &f.id, &t2.id, "round-1").unwrap();
    request_task_changes(&db, &f.id, &t2.id, "please rename").unwrap();
    assert_eq!(agent_done(&db, &t2), Err("approval_required"));

    // An open owner action on the task refuses until it is completed.
    let t3 = walked_to_awaiting(&db, &f, "feature 3");
    record_auto_approved(&db, &f.id, &t3.id, "round-1").unwrap();
    let ask = add_owner_action(&db, &f.id, Some(&t3.id), "confirm migration").unwrap();
    assert_eq!(agent_done(&db, &t3), Err("approval_required"));
    complete_owner_action(&db, &f.id, ask.id, "ok").unwrap();
    assert_eq!(agent_done(&db, &t3), Ok(TaskStage::Done));

    // Another task's note is not this task's.
    let t4 = walked_to_awaiting(&db, &f, "feature 4");
    assert_eq!(agent_done(&db, &t4), Err("approval_required"));
}

/// An auto-approval belongs to the round it was written in: a task the
/// lead sends back and brings to `awaiting_approval` again is not approved
/// by the old note (which is written once per review round).
#[test]
fn an_auto_approval_does_not_outlive_its_round() {
    let (db, f) = db_with_factory();
    let f = auto_approve_factory(&db, &f);
    let t = walked_to_awaiting(&db, &f, "feature");
    assert!(record_auto_approved(&db, &f.id, &t.id, "round-1").unwrap());

    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
    ] {
        move_task_for_agent(&db, &t.id, stage, None).unwrap();
    }
    // The same review round again writes no second note.
    assert!(!record_auto_approved(&db, &f.id, &t.id, "round-1").unwrap());
    assert_eq!(agent_done(&db, &t), Err("approval_required"));

    // A new review round that passes approves the new round.
    assert!(record_auto_approved(&db, &f.id, &t.id, "round-2").unwrap());
    assert_eq!(agent_done(&db, &t), Ok(TaskStage::Done));
}

/// Without the permission the note counts for nothing.
#[test]
fn an_auto_approved_note_needs_the_permission() {
    let (db, f) = db_with_factory();
    let t = walked_to_awaiting(&db, &f, "feature");
    record_auto_approved(&db, &f.id, &t.id, "round-1").unwrap();
    assert_eq!(agent_done(&db, &t), Err("approval_required"));
}

#[test]
fn suppression_hides_handled_events_and_ready_to_integrate_wakes_once() {
    let (db, f) = db_with_factory();
    let f = set_factory_perms(
        &db,
        &f,
        DeliveryMode::IntegrationBranch,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
    );
    let t = add_specced_task(&db, &f, "Auth", TaskRisk::Routine, &[], &[]);
    let r = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    mark_running(&db, &r.id, "w1", "s1").unwrap();
    settle_run(
        &db,
        &r.id,
        RunOutcome::Completed {
            report: Some(worker_done("done")),
        },
    )
    .unwrap();

    let batch_before = orchestration::pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(batch_before.items.len(), 1);
    let settled_id = batch_before.items[0].event_id;

    suppress_events(&db, &f.id, Some(&t.id), &[settled_id], "spawn_review").unwrap();
    let batch_after = orchestration::pending_wake(&db, &f.id).unwrap().unwrap();
    assert!(batch_after.items.is_empty());

    assert!(record_ready_to_integrate(&db, &f, &t, "round-1", "looks good").unwrap());
    assert!(!record_ready_to_integrate(&db, &f, &t, "round-1", "looks good").unwrap());

    let wake = orchestration::pending_wake(&db, &f.id).unwrap().unwrap();
    assert_eq!(wake.items.len(), 1);
    assert_eq!(wake.items[0].role, "auto-approved");
    assert!(wake.items[0].outcome.contains("factory/integ"));
}
