use chrono::TimeZone;

use super::*;
use crate::factory::journal::{add_owner_action, record_decision};
use crate::factory::lead::{NewLeadRun, create_draft_factory_with_lead};
use crate::factory::orchestration::set_attention;
use crate::factory::owner_review::request_task_changes;
use crate::factory::review_merge::{ReviewGroup, SealOutcome, new_group_id, seal_group};
use crate::factory::runs::{RunOutcome, mark_running, plan_run, settle_run};
use crate::factory::state::{
    NewTask, create_task, move_task, pause_factory, resume_factory, set_blocked,
};
use crate::factory::test_support::*;
use crate::model::{Factory, RecipeAgent};

// ----- helpers -----

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 0).unwrap()
}

fn worker(met: &[usize]) -> serde_json::Value {
    let mut r = serde_json::json!({
        "status": "completed", "prUrl": null, "branch": "b",
        "checks": [
            {"command": "make test", "passed": true, "summary": "ok"},
            {"command": "make lint", "passed": false, "summary": "1 warning"}
        ],
        "decisions": [], "unverified": ["windows"], "summary": "done",
    });
    if !met.is_empty() {
        r["acceptanceMet"] = serde_json::json!(met);
    }
    r
}

fn review(approve: bool, met: &[usize]) -> serde_json::Value {
    let mut r = serde_json::json!({
        "verdict": if approve { "approve" } else { "changes_requested" },
        "blocking": if approve { serde_json::json!([]) } else { serde_json::json!([{
            "path": "src/a.rs", "line": 9, "scenario": "Two calls race.\nMore.", "fix": "lock",
            "priority": "P1"
        }]) },
        "nits": [], "risksChecked": [], "summary": "r",
    });
    if !met.is_empty() {
        r["acceptanceMet"] = serde_json::json!(met);
    }
    r
}

fn completed(report: serde_json::Value) -> RunOutcome {
    RunOutcome::Completed {
        report: Some(report),
    }
}

fn start(db: &Database, f: &Factory, task: &FactoryTask, kind: RoleKind, ws: &str) -> FactoryRun {
    let run = plan_ok(db, f, Some(task), kind);
    mark_running(db, &run.id, ws, &format!("s-{}", run.id)).unwrap()
}

fn overview(db: &Database, f: &Factory) -> FactoryOverview {
    let now = Utc::now() + Duration::seconds(1);
    factory_overview(db, &f.id, now - Duration::hours(1), now).unwrap()
}

fn task_with_acceptance(db: &Database, f: &Factory, title: &str, n: usize) -> FactoryTask {
    create_task(
        db,
        NewTask {
            factory_id: f.id.clone(),
            title: title.into(),
            acceptance: (0..n).map(|i| format!("bullet {i}")).collect(),
            ..Default::default()
        },
    )
    .unwrap()
}

fn slots(o: &FactoryOverview) -> Vec<(usize, Option<String>)> {
    o.lanes
        .iter()
        .map(|l| (l.slot, l.run.as_ref().map(|r| r.run_id.clone())))
        .collect()
}

fn lead_input() -> NewLeadRun {
    NewLeadRun {
        role_id: "lead".into(),
        agent: RecipeAgent::default(),
        permission: "full".into(),
        chat_session_id: "lead-session".into(),
        choice_reason: None,
    }
}

// ----- health -----

fn inputs() -> HealthInputs {
    HealthInputs {
        status: Some(FactoryStatus::Active),
        capacity_left: 1,
        ..Default::default()
    }
}

#[test]
fn each_health_kind_and_its_numbers() {
    let h = health(&inputs());
    assert_eq!(h.kind, HealthKind::OnTrack);
    assert_eq!(h.detail.eta_seconds, None);
    let h = health(&HealthInputs {
        eta_seconds: Some(60),
        done: 1,
        total: 2,
        ..inputs()
    });
    assert_eq!(
        (h.kind, h.detail.eta_seconds),
        (HealthKind::OnTrack, Some(60))
    );

    let h = health(&HealthInputs {
        needs: vec![
            (30, vec!["b".into(), "c".into()]),
            (90, vec!["c".into()]),
            (10, vec![]),
        ],
        ..inputs()
    });
    assert_eq!(h.kind, HealthKind::WaitingOnYou);
    assert_eq!(
        (
            h.detail.count,
            h.detail.oldest_seconds,
            h.detail.blocks_tasks
        ),
        (Some(3), Some(90), Some(2))
    );

    let h = health(&HealthInputs {
        spent_usd: 5.0,
        budget_usd: Some(5.0),
        ..inputs()
    });
    assert_eq!(h.kind, HealthKind::Budget);
    assert_eq!(
        (h.detail.spent_usd, h.detail.budget_usd, h.detail.held),
        (Some(5.0), Some(5.0), false)
    );
    // Held for the budget though the owner has since raised it.
    let h = health(&HealthInputs {
        spent_usd: 5.0,
        budget_usd: Some(9.0),
        budget_wakes_held: true,
        ..inputs()
    });
    assert_eq!((h.kind, h.detail.held), (HealthKind::Budget, true));
    // No budget set: never a budget health, however much is spent.
    assert_eq!(
        health(&HealthInputs {
            spent_usd: 1e6,
            ..inputs()
        })
        .kind,
        HealthKind::OnTrack
    );

    let h = health(&HealthInputs {
        stalls: vec![(100, StallCause::NoRun), (400, StallCause::RunSilent)],
        ..inputs()
    });
    assert_eq!(h.kind, HealthKind::Stalled);
    assert_eq!(
        (
            h.detail.count,
            h.detail.longest_seconds,
            h.detail.cause,
            h.detail.lead
        ),
        (Some(2), Some(400), Some(StallCause::RunSilent), false)
    );
    let h = health(&HealthInputs {
        lead_silent_seconds: Some(700),
        stalls: vec![(100, StallCause::NoRun)],
        ..inputs()
    });
    assert_eq!(
        (h.detail.count, h.detail.longest_seconds, h.detail.lead),
        (Some(2), Some(700), true)
    );

    let h = health(&HealthInputs {
        capacity_left: 0,
        queued: 2,
        ..inputs()
    });
    assert_eq!((h.kind, h.detail.queued), (HealthKind::Capacity, Some(2)));
    // Full but nothing waits for a slot: on track.
    assert_eq!(
        health(&HealthInputs {
            capacity_left: 0,
            ..inputs()
        })
        .kind,
        HealthKind::OnTrack
    );

    let h = health(&HealthInputs {
        status: Some(FactoryStatus::Paused),
        paused_seconds: Some(120),
        ..inputs()
    });
    assert_eq!(
        (h.kind, h.detail.seconds, h.detail.by_owner),
        (HealthKind::Paused, Some(120), None)
    );
    assert_eq!(
        health(&HealthInputs {
            status: Some(FactoryStatus::Paused),
            never_started: true,
            ..inputs()
        })
        .kind,
        HealthKind::NeverStarted
    );
    assert_eq!(
        health(&HealthInputs {
            done: 3,
            total: 3,
            ..inputs()
        })
        .kind,
        HealthKind::Done
    );
    for ended in [FactoryStatus::Completed, FactoryStatus::Archived] {
        assert_eq!(
            health(&HealthInputs {
                status: Some(ended),
                ..inputs()
            })
            .kind,
            HealthKind::Done
        );
    }
}

#[test]
fn health_follows_its_precedence() {
    // Everything at once, then peel one cause off at a time.
    let mut h = HealthInputs {
        needs: vec![(5, vec![])],
        spent_usd: 9.0,
        budget_usd: Some(1.0),
        stalls: vec![(5, StallCause::NoRun)],
        capacity_left: 0,
        queued: 1,
        done: 1,
        total: 1,
        ..inputs()
    };
    let mut seen = Vec::new();
    seen.push(health(&h).kind);
    h.needs.clear();
    seen.push(health(&h).kind);
    h.budget_usd = None;
    seen.push(health(&h).kind);
    h.stalls.clear();
    seen.push(health(&h).kind);
    h.queued = 0;
    seen.push(health(&h).kind);
    assert_eq!(
        seen,
        [
            HealthKind::WaitingOnYou,
            HealthKind::Budget,
            HealthKind::Stalled,
            HealthKind::Capacity,
            HealthKind::Done,
        ]
    );
    // Paused comes after capacity and stalls but before done.
    h.status = Some(FactoryStatus::Paused);
    assert_eq!(health(&h).kind, HealthKind::Paused);
    h.stalls = vec![(5, StallCause::NoRun)];
    assert_eq!(health(&h).kind, HealthKind::Stalled);
    // A never-started draft and an ended factory win over everything.
    h.needs = vec![(5, vec![])];
    h.never_started = true;
    assert_eq!(health(&h).kind, HealthKind::NeverStarted);
    h.status = Some(FactoryStatus::Completed);
    assert_eq!(health(&h).kind, HealthKind::Done);
}

// ----- pace and projection -----

#[test]
fn pace_counts_days_takes_the_median_and_needs_two_done_for_an_eta() {
    let since = t0();
    let now = since + Duration::hours(12);
    let h = Duration::hours;
    let done = [
        since + h(1),
        since - h(1),
        since - h(30),
        since - Duration::days(8),
    ];
    let p = pace(&done, &[300, 100, 200], 2, since, now);
    assert_eq!(p.done_per_day, [0, 0, 0, 0, 1, 1, 1]);
    assert_eq!(p.done_today, 1);
    assert_eq!(p.median_to_ready_seconds, Some(200));
    // The recent three (the last seven days) took 42 h from the first of
    // them to now: 14 h a task, two left.
    assert_eq!(p.eta_seconds, Some(2 * 14 * 3600));

    let p = pace(&done[..1], &[100, 200, 300, 400], 5, since, now);
    assert_eq!(p.median_to_ready_seconds, Some(250));
    assert_eq!(p.eta_seconds, None, "one done task is not a pace");
    let p = pace(&[], &[], 3, since, now);
    assert_eq!(p.done_per_day, vec![0; PACE_DAYS]);
    assert_eq!((p.median_to_ready_seconds, p.eta_seconds), (None, None));
    // Two old completions still give a pace: at least the newest two.
    let old = [now - Duration::days(20), now - Duration::days(10)];
    assert_eq!(
        pace(&old, &[], 1, since, now).eta_seconds,
        Some(20 * 86_400 / 2)
    );
    // Nothing left: done.
    assert_eq!(pace(&old, &[], 0, since, now).eta_seconds, Some(0));
}

#[test]
fn projection_needs_two_done_tasks_and_flags_over_budget() {
    let p = projection(10.0, Some(20.0), &[2.0, 4.0], 3);
    assert_eq!(p.projected_usd, Some(19.0));
    assert!(!p.over_budget);
    assert!(projection(10.0, Some(18.0), &[2.0, 4.0], 3).over_budget);
    let p = projection(10.0, Some(20.0), &[2.0], 3);
    assert_eq!((p.projected_usd, p.over_budget), (None, false));
    assert!(
        projection(20.0, Some(20.0), &[], 3).over_budget,
        "spent reached it"
    );
    let p = projection(50.0, None, &[2.0, 4.0], 3);
    assert_eq!((p.projected_usd, p.over_budget), (Some(59.0), false));
}

// ----- unblocks and needs you -----

#[test]
fn unblocks_counts_direct_dependents_and_chains_that_end_at_the_task() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    let x = add_task(&db, &f, "x");
    let b = add_task_with(&db, &f, "b", &[&a.id], &[]);
    let c = add_task_with(&db, &f, "c", &[&b.id], &[]);
    let d = add_task_with(&db, &f, "d", &[&a.id, &x.id], &[]);
    let e = add_task_with(&db, &f, "e", &[&b.id, &x.id], &[]);
    let done = add_task(&db, &f, "done");
    force_stage(&db, &done, TaskStage::Done);
    let g = add_task_with(&db, &f, "g", &[&done.id, &a.id], &[]);
    let tasks = db.list_factory_tasks(&f.id).unwrap();
    // b and d directly; c and g through chains that end at a. e also
    // waits on x, so a alone does not free it.
    assert_eq!(
        blocked_by(&a.id, &tasks),
        [b.id.clone(), c.id.clone(), d.id.clone(), g.id.clone()]
    );
    assert_eq!(unblocks(&a.id, &tasks), 4);
    assert_eq!(blocked_by(&x.id, &tasks), [d.id.clone(), e.id.clone()]);
    assert_eq!(unblocks(&c.id, &tasks), 0);
    assert_eq!(unblocks(&done.id, &tasks), 0, "dependents of a done task");
}

#[test]
fn needs_you_lists_approvals_questions_and_actions_by_what_they_unblock() {
    let (db, f) = db_with_factory();
    let a = add_task(&db, &f, "a");
    add_task_with(&db, &f, "after a", &[&a.id], &[]);
    let q = add_task(&db, &f, "q");
    let ok = add_task(&db, &f, "ok");
    // Oldest: an untagged action.
    let untagged = add_owner_action(&db, &f.id, None, "Add the CI secret\nsteps").unwrap();
    // An approval ask on `ok`, with a PR and a review.
    let impl_ok = start(&db, &f, &ok, RoleKind::Implement, "w1");
    settle_run(&db, &impl_ok.id, completed(worker(&[]))).unwrap();
    let rev = start(&db, &f, &ok, RoleKind::Review, "w1");
    settle_run(&db, &rev.id, completed(review(true, &[]))).unwrap();
    crate::factory::state::link_pr(&db, &ok.id, Some(7), Some("pr7")).unwrap();
    move_task(&db, &ok.id, TaskStage::AwaitingApproval, None).unwrap();
    let ask = add_owner_action(&db, &f.id, Some(&ok.id), "Approve ok").unwrap();
    // A question from a run on q.
    let asking = start(&db, &f, &q, RoleKind::Implement, "w2");
    set_attention(&db, &asking.id, true).unwrap();
    // Newest: an action on a, which holds up one task.
    let on_a = add_owner_action(&db, &f.id, Some(&a.id), "Pick a library").unwrap();

    let o = overview(&db, &f);
    let kinds: Vec<_> = o
        .needs_you
        .iter()
        .map(|n| (n.kind, n.event_id, n.run_id.clone()))
        .collect();
    assert_eq!(
        kinds,
        [
            (NeedKind::Action, Some(on_a.id), None),
            (NeedKind::Action, Some(untagged.id), None),
            (NeedKind::Approval, Some(ask.id), None),
            (NeedKind::Question, None, Some(asking.id.clone())),
        ],
        "most unblocked first, then oldest first"
    );
    let first = &o.needs_you[0];
    assert_eq!(
        (first.unblocks, first.task_title.as_deref()),
        (1, Some("a"))
    );
    assert_eq!(o.needs_you[1].summary, "Add the CI secret");
    let approval = &o.needs_you[2];
    assert_eq!(
        (approval.pr_number, approval.pr_url.as_deref()),
        (Some(7), Some("pr7"))
    );
    let tally = approval.review.unwrap();
    assert_eq!(
        (
            tally.reviewers,
            tally.reported,
            tally.approve,
            tally.verdict
        ),
        (1, 1, 1, Some(ReviewVerdict::Approve))
    );
    let question = &o.needs_you[3];
    assert_eq!(
        question.chat_session_id.as_deref(),
        Some(format!("s-{}", asking.id).as_str())
    );
    assert_eq!(o.health.kind, HealthKind::WaitingOnYou);
    assert_eq!(
        (o.health.detail.count, o.health.detail.blocks_tasks),
        (Some(4), Some(1))
    );
}

// ----- lanes -----

#[test]
fn a_lane_keeps_its_slot_while_others_settle_and_a_freed_slot_is_reused() {
    let (db, f) = db_with_factory();
    let (a, b, c) = (
        add_task(&db, &f, "a"),
        add_task(&db, &f, "b"),
        add_task(&db, &f, "c"),
    );
    let ra = start(&db, &f, &a, RoleKind::Implement, "w1");
    let rb = start(&db, &f, &b, RoleKind::Implement, "w2");
    let o = overview(&db, &f);
    assert_eq!(
        slots(&o),
        [(1, Some(ra.id.clone())), (2, Some(rb.id.clone()))]
    );
    assert_eq!(o.workers_busy, 2);

    settle_run(&db, &ra.id, completed(worker(&[]))).unwrap();
    let o = overview(&db, &f);
    assert_eq!(
        slots(&o),
        [(1, None), (2, Some(rb.id.clone()))],
        "b keeps slot 2 after a settles"
    );
    assert_eq!(o.workers_busy, 1);

    let rc = start(&db, &f, &c, RoleKind::Implement, "w3");
    assert_eq!(
        slots(&overview(&db, &f)),
        [(1, Some(rc.id.clone())), (2, Some(rb.id.clone()))]
    );
    // A review of a beside both: one more lane past max_workers, never dropped.
    let rv = start(&db, &f, &a, RoleKind::Review, "w1");
    let o = overview(&db, &f);
    assert_eq!(
        slots(&o),
        [
            (1, Some(rc.id.clone())),
            (2, Some(rb.id.clone())),
            (3, Some(rv.id.clone()))
        ]
    );
    let lane = o.lanes[2].run.as_ref().unwrap();
    assert_eq!(
        (
            lane.role_kind,
            lane.review_round,
            lane.task_title.as_deref()
        ),
        (RoleKind::Review, Some(1), Some("a"))
    );
    assert_eq!(lane.review.unwrap().reading, 1);
}

#[test]
fn a_lane_carries_cost_acceptance_and_the_lead() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 3);
    let run = start(&db, &f, &t, RoleKind::Implement, "w1");
    db.upsert_turn_usage(&usage("m1", &format!("s-{}", run.id), Some(1.5)))
        .unwrap();
    let o = overview(&db, &f);
    let lane = o.lanes[0].run.as_ref().unwrap();
    assert_eq!(lane.cost_usd, 1.5);
    assert_eq!((lane.acceptance.met, lane.acceptance.total), (0, 3));
    assert_eq!(lane.role_label, "implement", "no label: the role id");
    assert_eq!(lane.status, RunStatus::Running);
    // No lead run: stopped.
    assert_eq!(o.lead.state, LeadState::Stopped);
}

// ----- acceptance -----

#[test]
fn acceptance_is_the_union_of_the_newest_worker_and_review_reports() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 3);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    // An index past the bullets is ignored.
    settle_run(&db, &i.id, completed(worker(&[0, 5]))).unwrap();
    let r = start(&db, &f, &t, RoleKind::Review, "w1");
    settle_run(&db, &r.id, completed(review(false, &[2]))).unwrap();
    let o = overview(&db, &f);
    assert_eq!(
        o.acceptance[&t.id],
        AcceptanceProgress {
            met: 2,
            total: 3,
            indices: vec![0, 2]
        }
    );
    // A newer worker report replaces the older one's.
    let fix = start(&db, &f, &t, RoleKind::Fix, "w1");
    settle_run(&db, &fix.id, completed(worker(&[1]))).unwrap();
    assert_eq!(overview(&db, &f).acceptance[&t.id].indices, [1, 2]);
    // A task with no bullets is left out.
    add_task(&db, &f, "none");
    assert_eq!(overview(&db, &f).acceptance.len(), 1);
}

/// A sealed group of reviewers on `t`, each settled with `acceptanceMet`
/// `mets[i]` (`None`: the member failed without a report), and its merge
/// run started (queued): the merge run.
fn group_round(
    db: &Database,
    f: &Factory,
    t: &FactoryTask,
    mets: &[Option<&[usize]>],
) -> FactoryRun {
    use crate::factory::review_merge::{GroupState, MergeStart, group_state, merge_agent};
    let mut recipe_owner = db.get_factory(&f.id).unwrap().unwrap();
    for role in &mut recipe_owner.recipe.roles {
        role.agents = vec![RecipeAgent::default()];
    }
    let f = &db.update_factory(&recipe_owner).unwrap().unwrap();
    let mut members = Vec::new();
    for n in 0..mets.len() {
        let mut req = plan(f, Some(t), RoleKind::Review);
        req.permission = Some("review".into());
        let run = plan_run(db, req).unwrap();
        mark_running(db, &run.id, "w1", &format!("rev-{}-{n}", t.id)).unwrap();
        members.push(run.id);
    }
    let g = ReviewGroup {
        group_id: new_group_id(),
        factory_id: f.id.clone(),
        task_id: Some(t.id.clone()),
        role_id: "review".into(),
        members: members.clone(),
        sealed_at: String::new(),
    };
    assert_eq!(seal_group(db, &g).unwrap(), SealOutcome::Sealed);
    for (id, met) in members.iter().zip(mets) {
        let outcome = match met {
            Some(met) => completed(review(true, met)),
            None => RunOutcome::Failed {
                error: "no report".into(),
            },
        };
        settle_run(db, id, outcome).unwrap();
    }
    let state = group_state(db, &g, Utc::now()).unwrap();
    let GroupState::Merge { role, .. } = state else {
        panic!("not ready to merge: {state:?}");
    };
    let MergeStart::Started(run) =
        crate::factory::review_merge::start_group_merge(db, &g, &role, merge_agent(&role), None)
            .unwrap()
    else {
        panic!("merge not started");
    };
    *run
}

/// The live case: three reviewers reported `acceptanceMet`, the merge run
/// did not. The bullets every reporting member marked met count.
#[test]
fn a_group_merge_without_acceptance_met_reads_what_every_member_marked() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 6);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    let merge = group_round(
        &db,
        &f,
        &t,
        &[
            Some(&[0, 1, 2, 4, 5]),
            Some(&[0, 1, 2, 3, 4]),
            Some(&[0, 1, 3, 4, 5]),
        ],
    );
    mark_running(&db, &merge.id, "w1", "merge-s").unwrap();
    settle_run(&db, &merge.id, completed(review(true, &[]))).unwrap();
    // Equal to no member's set: the intersection, not any one report.
    let want = AcceptanceProgress {
        met: 3,
        total: 6,
        indices: vec![0, 1, 4],
    };
    assert_eq!(overview(&db, &f).acceptance[&t.id], want);
    assert_eq!(task_story(&db, &t.id, Utc::now()).unwrap().acceptance, want);
}

#[test]
fn a_group_merge_carrying_acceptance_met_wins() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 6);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    let merge = group_round(&db, &f, &t, &[Some(&[0, 1, 2]), Some(&[0, 1, 2, 3])]);
    mark_running(&db, &merge.id, "w1", "merge-s").unwrap();
    settle_run(&db, &merge.id, completed(review(true, &[5]))).unwrap();
    assert_eq!(overview(&db, &f).acceptance[&t.id].indices, [5]);
}

/// A member that reported with no `acceptanceMet` (an empty list is not
/// stored) marked none met: the intersection is empty.
#[test]
fn a_member_reporting_none_met_empties_the_intersection() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 6);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    let merge = group_round(&db, &f, &t, &[Some(&[]), Some(&[0, 1, 2, 3, 4, 5])]);
    mark_running(&db, &merge.id, "w1", "merge-s").unwrap();
    settle_run(&db, &merge.id, completed(review(true, &[]))).unwrap();
    assert_eq!(
        overview(&db, &f).acceptance[&t.id],
        AcceptanceProgress {
            met: 0,
            total: 6,
            indices: vec![]
        }
    );
}

/// A member that failed without a report is skipped, not read as "none".
#[test]
fn a_failed_member_is_skipped() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 6);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    let merge = group_round(&db, &f, &t, &[Some(&[0, 1, 2]), None, Some(&[1, 2, 3])]);
    mark_running(&db, &merge.id, "w1", "merge-s").unwrap();
    settle_run(&db, &merge.id, completed(review(true, &[]))).unwrap();
    assert_eq!(overview(&db, &f).acceptance[&t.id].indices, [1, 2]);
}

/// Until the merge run completes (queued, or failed), the newest member
/// report counts, as before.
#[test]
fn a_pending_or_failed_merge_reads_the_newest_member() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 6);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    let merge = group_round(&db, &f, &t, &[Some(&[0, 1]), Some(&[2, 3])]);
    assert_eq!(overview(&db, &f).acceptance[&t.id].indices, [2, 3]);
    mark_running(&db, &merge.id, "w1", "merge-s").unwrap();
    settle_run(
        &db,
        &merge.id,
        RunOutcome::Failed {
            error: "merge failed".into(),
        },
    )
    .unwrap();
    assert_eq!(overview(&db, &f).acceptance[&t.id].indices, [2, 3]);
}

#[test]
fn a_single_reviewer_without_acceptance_met_still_counts_nothing() {
    let (db, f) = db_with_factory();
    let t = task_with_acceptance(&db, &f, "t", 3);
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[0]))).unwrap();
    let r = start(&db, &f, &t, RoleKind::Review, "w1");
    settle_run(&db, &r.id, completed(review(true, &[]))).unwrap();
    assert_eq!(overview(&db, &f).acceptance[&t.id].indices, [0]);
}

// ----- an approval's blocking count under a review loop -----

/// Give the review role a loop that blocks on P0 and P1 (the default).
fn with_p0_p1_loop(db: &Database, f: &Factory) -> Factory {
    let mut factory = db.get_factory(&f.id).unwrap().unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.review_loop = Some(crate::model::factory_review_loop::ReviewLoop {
                auto_rounds: 3,
                ..Default::default()
            });
        }
    }
    db.update_factory(&factory).unwrap().unwrap()
}

fn review_with(priority: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [{"path": "src/a.rs", "line": 9, "scenario": "s", "fix": "f",
            "priority": priority}],
        "nits": [], "risksChecked": [], "summary": "r",
    })
}

/// A task awaiting approval after one review run whose report is `report`,
/// its round claimed and, with `resolved`, resolved as the engine records
/// it (the ledger holds the report's one finding, `F1`), then a fix run
/// with `fix` as its report, when given.
fn approval_after_review(
    db: &Database,
    f: &Factory,
    report: serde_json::Value,
    resolved: Option<crate::model::factory_review_loop::LoopStep>,
    fix: Option<serde_json::Value>,
) -> FactoryTask {
    use crate::factory::review_rounds::{
        REVIEW_ROUND_RESOLVED, RoundOpened, RoundResolved, claim_round, round_key,
    };
    use crate::model::factory_review_loop::{LedgerFinding, ReviewRoundRecord};
    let t = add_task(db, f, "t");
    let i = start(db, f, &t, RoleKind::Implement, "w1");
    settle_run(db, &i.id, completed(worker(&[]))).unwrap();
    let r = start(db, f, &t, RoleKind::Review, "w1");
    let priority = report["blocking"][0]["priority"].clone();
    settle_run(db, &r.id, completed(report)).unwrap();
    let opened = RoundOpened {
        round: 1,
        role_id: "review".into(),
        members: vec![r.id.clone()],
        loop_on: true,
        ..Default::default()
    };
    let key = claim_round(db, &f.id, &t.id, &opened).unwrap().unwrap();
    assert_eq!(key, round_key(&t.id, 0, 1));
    if let Some(step) = resolved {
        let data = serde_json::to_value(RoundResolved {
            record: ReviewRoundRecord {
                round: 1,
                counts: true,
                step: Some(step),
                ..Default::default()
            },
            ledger: vec![LedgerFinding {
                id: "F1".into(),
                round_raised: 1,
                priority: serde_json::from_value(priority).ok(),
                path: "src/a.rs".into(),
                line: Some(9),
                scenario: "s".into(),
                ..Default::default()
            }],
            loop_on: true,
            ..Default::default()
        })
        .unwrap();
        db.resolve_review_round_once(
            &f.id,
            &t.id,
            &key,
            REVIEW_ROUND_RESOLVED,
            "resolved",
            &data,
            &[],
        )
        .unwrap()
        .unwrap();
    }
    if let Some(report) = fix {
        let run = start(db, f, &t, RoleKind::Fix, "w1");
        settle_run(db, &run.id, completed(report)).unwrap();
    }
    // The review run moved the task to `in_review`.
    let t = force_stage(db, &t, TaskStage::InReview);
    move_task(db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    add_owner_action(db, &f.id, Some(&t.id), "Approve t").unwrap();
    t
}

fn approval_tally(db: &Database, f: &Factory) -> RoundTally {
    overview(db, f)
        .needs_you
        .iter()
        .find(|n| n.kind == NeedKind::Approval)
        .and_then(|n| n.review)
        .expect("an approval with its review")
}

/// The live case: the loop blocks on P0/P1, the round's only finding was
/// a P2 and the round converged. The raw count and verdict stay; the
/// loop's count is 0.
#[test]
fn a_p2_under_a_p0_p1_loop_counts_no_open_blocking_finding() {
    use crate::model::factory_review_loop::LoopStep;
    for resolved in [Some(LoopStep::Converged), None] {
        let (db, f) = db_with_factory();
        let f = with_p0_p1_loop(&db, &f);
        approval_after_review(&db, &f, review_with("P2"), resolved.clone(), None);
        let tally = approval_tally(&db, &f);
        assert_eq!(
            (tally.blocking, tally.open_blocking, tally.verdict),
            (1, Some(0), Some(ReviewVerdict::ChangesRequested)),
            "resolved: {resolved:?}"
        );
    }
}

/// A P1 counts until a fix report says it was fixed.
#[test]
fn a_p1_counts_until_a_fix_report_addresses_it() {
    use crate::model::factory_review_loop::LoopStep;
    let mut fixed = worker(&[]);
    fixed["findingsAddressed"] = serde_json::json!([{"id": "F1", "outcome": "fixed"}]);
    for (fix, want) in [(None, Some(1)), (Some(fixed), Some(0))] {
        let (db, f) = db_with_factory();
        let f = with_p0_p1_loop(&db, &f);
        approval_after_review(
            &db,
            &f,
            review_with("P1"),
            Some(LoopStep::FixThenReview),
            fix,
        );
        let tally = approval_tally(&db, &f);
        assert_eq!((tally.blocking, tally.open_blocking), (1, want));
    }
}

#[test]
fn without_a_loop_an_approval_tally_is_as_before() {
    let (db, f) = db_with_factory();
    approval_after_review(&db, &f, review_with("P2"), None, None);
    let tally = approval_tally(&db, &f);
    assert_eq!(
        (tally.blocking, tally.open_blocking, tally.verdict),
        (1, None, Some(ReviewVerdict::ChangesRequested))
    );
}

// ----- up next -----

fn waits(o: &FactoryOverview) -> Vec<(String, WaitsOn)> {
    o.up_next
        .iter()
        .map(|n| (n.title.clone(), n.waits_on.clone()))
        .collect()
}

#[test]
fn waits_on_names_one_thing_in_precedence_order() {
    let (db, f) = db_with_factory();
    let holder = add_task_with(&db, &f, "holder", &[], &["src/hot.rs"]);
    let dep = add_task(&db, &f, "dep");
    let blocked = add_task_with(&db, &f, "blocked", &[&dep.id], &[]);
    set_blocked(&db, &blocked.id, "finance\nmore").unwrap();
    let waits_dep = add_task_with(&db, &f, "waits dep", &[&dep.id], &[]);
    add_owner_action(&db, &f.id, Some(&waits_dep.id), "also asks").unwrap();
    let owner = add_task_with(&db, &f, "owner", &[], &["src/hot.rs"]);
    let ask = add_owner_action(&db, &f.id, Some(&owner.id), "decide").unwrap();
    add_task_with(&db, &f, "lease", &[], &["src/hot.rs"]);
    add_task(&db, &f, "ready 1");
    add_task(&db, &f, "ready 2");
    let run = start(&db, &f, &holder, RoleKind::Implement, "w1");

    let o = overview(&db, &f);
    let got = waits(&o);
    assert_eq!(got[0].0, "dep");
    assert_eq!(got[0].1, WaitsOn::Ready { position: 1 });
    assert_eq!(
        got[1].1,
        WaitsOn::Blocked {
            reason: "finance".into()
        }
    );
    assert_eq!(
        got[2].1,
        WaitsOn::Dependency {
            tasks: vec![TaskRef {
                id: dep.id.clone(),
                title: "dep".into()
            }]
        }
    );
    assert_eq!(got[3].1, WaitsOn::Owner { event_id: ask.id });
    let WaitsOn::Lease {
        resource,
        holder_task_title,
        holder_run_id,
        ..
    } = &got[4].1
    else {
        panic!("{:?}", got[4]);
    };
    assert_eq!(
        (
            resource.as_str(),
            holder_task_title.as_deref(),
            holder_run_id.as_deref()
        ),
        ("src/hot.rs", Some("holder"), Some(run.id.as_str()))
    );
    assert_eq!(got[5].1, WaitsOn::Ready { position: 2 });
    assert_eq!(got[6].1, WaitsOn::Ready { position: 3 });

    // Every slot busy: the ready ones wait for a slot, the rest keep theirs.
    let ready = o.up_next.iter().find(|n| n.title == "ready 1").unwrap();
    let ready = db.get_factory_task(&ready.task_id).unwrap().unwrap();
    start(&db, &f, &ready, RoleKind::Implement, "w2");
    let o = overview(&db, &f);
    let got = waits(&o);
    assert_eq!(got[0].1, WaitsOn::Slot);
    assert!(matches!(got[4].1, WaitsOn::Lease { .. }));
    assert_eq!(got.last().unwrap().1, WaitsOn::Slot);
    assert_eq!(o.health.kind, HealthKind::WaitingOnYou);
}

#[test]
fn a_task_in_review_waits_for_its_review_until_one_starts() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
    let o = overview(&db, &f);
    assert_eq!(o.up_next.len(), 1);
    assert_eq!(
        (o.up_next[0].stage, &o.up_next[0].waits_on),
        (TaskStage::InReview, &WaitsOn::Ready { position: 1 })
    );
    start(&db, &f, &t, RoleKind::Review, "w1");
    assert!(overview(&db, &f).up_next.is_empty());
}

// ----- factory states -----

#[test]
fn an_empty_factory_is_on_track_with_empty_lanes() {
    let (db, f) = db_with_factory();
    let o = overview(&db, &f);
    assert_eq!(o.health.kind, HealthKind::OnTrack);
    assert_eq!((o.done, o.total, o.workers_busy), (0, 0, 0));
    assert_eq!(slots(&o), [(1, None), (2, None)]);
    assert!(o.needs_you.is_empty() && o.up_next.is_empty() && o.finished.is_empty());
    assert_eq!(o.pace.done_per_day, vec![0; PACE_DAYS]);
    assert_eq!(o.spend, SpendProjection::default());
    assert_eq!(o.paused_seconds, None);
}

#[test]
fn a_never_started_draft_is_not_working_and_not_stalled() {
    let db = Database::open_in_memory().unwrap();
    seed(&db);
    let (f, _) = create_draft_factory_with_lead(
        &db,
        new_factory("lead"),
        vec![NewTask {
            title: "a".into(),
            ..Default::default()
        }],
        lead_input(),
        None,
    )
    .unwrap();
    let o = overview(&db, &f);
    assert!(o.never_started);
    assert_eq!(o.health.kind, HealthKind::NeverStarted);
    assert_eq!(o.workers_busy, 0);
    assert_eq!(o.lead.state, LeadState::Stopped);
    let rows = crate::factory::insights::factories_overview(&db, t0()).unwrap();
    assert_eq!(
        rows[0].health.as_ref().unwrap().kind,
        HealthKind::NeverStarted
    );
    assert!(rows[0].never_started);
}

#[test]
fn a_paused_factory_says_since_when_and_an_ended_one_is_done() {
    let (db, f) = db_with_factory();
    add_task(&db, &f, "a");
    pause_factory(&db, &f.id).unwrap();
    let o = overview(&db, &f);
    assert_eq!(o.health.kind, HealthKind::Paused);
    assert!(o.paused_seconds.is_some() && o.paused_seconds == o.health.detail.seconds);
    assert!(!o.never_started);
    assert_eq!(o.lead.state, LeadState::Stopped);
    resume_factory(&db, &f.id).unwrap();
    assert_eq!(overview(&db, &f).paused_seconds, None);
    crate::factory::state::complete_factory(&db, &f.id).unwrap();
    assert_eq!(overview(&db, &f).health.kind, HealthKind::Done);
}

#[test]
fn spend_against_a_budget_and_without_one() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let run = start(&db, &f, &t, RoleKind::Implement, "w1");
    db.upsert_turn_usage(&usage("m1", &format!("s-{}", run.id), Some(3.0)))
        .unwrap();
    let o = overview(&db, &f);
    assert_eq!(o.spend.budget_usd, None);
    assert_eq!(o.spend.spent_usd, 3.0);
    assert!(!o.spend.over_budget);
    assert_ne!(o.health.kind, HealthKind::Budget);

    let mut with_budget = db.get_factory(&f.id).unwrap().unwrap();
    with_budget.budget_usd = Some(2.0);
    db.update_factory(&with_budget).unwrap();
    let o = overview(&db, &f);
    assert!(o.spend.over_budget);
    assert_eq!(o.health.kind, HealthKind::Budget);
    assert_eq!(
        (o.health.detail.spent_usd, o.health.detail.budget_usd),
        (Some(3.0), Some(2.0))
    );
}

#[test]
fn finished_lists_awaiting_then_done_newest_first_with_cycle_fixes_and_cost() {
    let (db, f) = db_with_factory();
    let mut ids = Vec::new();
    for (name, ws) in [("first", "w1"), ("second", "w2"), ("waiting", "w3")] {
        let t = add_task(&db, &f, name);
        let i = start(&db, &f, &t, RoleKind::Implement, ws);
        db.upsert_turn_usage(&usage(
            &format!("m-{name}"),
            &format!("s-{}", i.id),
            Some(1.0),
        ))
        .unwrap();
        settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
        let r = start(&db, &f, &t, RoleKind::Review, ws);
        settle_run(&db, &r.id, completed(review(false, &[]))).unwrap();
        let fix = start(&db, &f, &t, RoleKind::Fix, ws);
        settle_run(&db, &fix.id, completed(worker(&[]))).unwrap();
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
        if name != "waiting" {
            move_task(&db, &t.id, TaskStage::Done, None).unwrap();
        }
        ids.push(t.id);
    }
    let o = overview(&db, &f);
    let order: Vec<_> = o.finished.iter().map(|x| x.title.as_str()).collect();
    assert_eq!(order, ["waiting", "second", "first"]);
    let first = &o.finished[2];
    assert_eq!(
        (first.stage, first.fix_rounds, first.cost_usd),
        (TaskStage::Done, 1, 1.0)
    );
    assert!(first.cycle_seconds.is_some() && first.finished_at.is_some());
    assert_eq!((o.done, o.total), (2, 3));
    assert_eq!(o.pace.done_today, 2);
    assert_eq!(
        o.spend.projected_usd,
        Some(4.0),
        "3 spent, 1 left at $1 a task"
    );
    assert!(o.pace.median_to_ready_seconds.is_some());
}

// ----- the story -----

#[test]
fn the_story_merges_decisions_runs_a_panel_round_and_owner_events_in_time_order() {
    let (db, f) = db_with_factory();
    let mut f = db.get_factory(&f.id).unwrap().unwrap();
    f.permissions.merge_after_approval = true;
    let f = db.update_factory(&f).unwrap().unwrap();
    let t = task_with_acceptance(&db, &f, "Login", 2);
    record_decision(
        &db,
        &f.id,
        Some(&t.id),
        "Send it to Claude\n\nReason: it read the file",
    )
    .unwrap();
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    db.upsert_turn_usage(&usage("m1", &format!("s-{}", i.id), Some(1.0)))
        .unwrap();
    settle_run(&db, &i.id, completed(worker(&[0]))).unwrap();

    // A panel of two reviewers.
    let mut members = Vec::new();
    for (n, approve) in [(0, true), (1, false)] {
        let mut req = plan(&f, Some(&t), RoleKind::Review);
        req.permission = Some("review".into());
        let run = plan_run(&db, req).unwrap();
        let run = mark_running(&db, &run.id, "w1", &format!("rev-{n}")).unwrap();
        db.upsert_turn_usage(&usage(&format!("r{n}"), &format!("rev-{n}"), Some(0.5)))
            .unwrap();
        members.push((run.id, approve));
    }
    let g = ReviewGroup {
        group_id: new_group_id(),
        factory_id: f.id.clone(),
        task_id: Some(t.id.clone()),
        role_id: "review".into(),
        members: members.iter().map(|(id, _)| id.clone()).collect(),
        sealed_at: String::new(),
    };
    assert_eq!(seal_group(&db, &g).unwrap(), SealOutcome::Sealed);
    // Mid-round, the drawer's "right now" is the panel.
    let mid = task_story(&db, &t.id, Utc::now()).unwrap();
    assert_eq!(mid.right_now.len(), 1);
    assert_eq!(mid.right_now[0].review.unwrap().reading, 2);
    assert_eq!(mid.next.kind, NextStepKind::Wait);
    for (id, approve) in &members {
        settle_run(&db, id, completed(review(*approve, &[1]))).unwrap();
    }
    let fix = start(&db, &f, &t, RoleKind::Fix, "w1");
    settle_run(&db, &fix.id, completed(worker(&[]))).unwrap();
    move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
    move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    let ask = add_owner_action(&db, &f.id, Some(&t.id), "Approve Login").unwrap();
    request_task_changes(&db, &f.id, &t.id, "Rename the button\nplease").unwrap();

    let s = task_story(&db, &t.id, Utc::now()).unwrap();
    let kinds: Vec<&str> = s
        .entries
        .iter()
        .map(|e| match e {
            StoryEntry::Decision { .. } => "decision",
            StoryEntry::StageChanged { .. } => "stage",
            StoryEntry::Run { .. } => "run",
            StoryEntry::ReviewRound { .. } => "review",
            StoryEntry::OwnerAction { .. } => "owner",
            StoryEntry::ChangeRequest { .. } => "changes",
        })
        .collect();
    let pos = |k: &str| kinds.iter().position(|x| *x == k).unwrap();
    assert!(pos("decision") < pos("run"));
    assert!(pos("run") < pos("review"));
    assert!(pos("review") < pos("owner") && pos("owner") < pos("changes"));
    let StoryEntry::Decision {
        reason, summary, ..
    } = &s.entries[pos("decision")]
    else {
        unreachable!()
    };
    assert_eq!(
        (summary.as_str(), reason.as_deref()),
        ("Send it to Claude", Some("it read the file"))
    );
    let StoryEntry::Run {
        checks_passed,
        checks_total,
        unverified,
        ..
    } = &s.entries[pos("run")]
    else {
        unreachable!()
    };
    assert_eq!((*checks_passed, *checks_total, *unverified), (1, 2, 1));
    let StoryEntry::ReviewRound {
        round,
        tally,
        findings,
        ..
    } = &s.entries[pos("review")]
    else {
        unreachable!()
    };
    assert_eq!(*round, 1);
    assert_eq!(
        (
            tally.reviewers,
            tally.reported,
            tally.approve,
            tally.changes_requested
        ),
        (2, 2, 1, 1)
    );
    assert_eq!(
        tally.verdict,
        Some(ReviewVerdict::ChangesRequested),
        "the worst wins"
    );
    assert_eq!(findings.len(), 1);
    assert_eq!(
        (
            findings[0].path.as_str(),
            findings[0].line,
            findings[0].scenario.as_str()
        ),
        ("src/a.rs", Some(9), "Two calls race.")
    );
    let StoryEntry::OwnerAction {
        event_id,
        approval,
        done_at,
        ..
    } = &s.entries[pos("owner")]
    else {
        unreachable!()
    };
    assert_eq!((*event_id, *approval), (ask.id, true));
    assert!(done_at.is_some(), "the change request closed it");
    let StoryEntry::ChangeRequest { note, .. } = &s.entries[pos("changes")] else {
        unreachable!()
    };
    assert_eq!(note, "Rename the button");
    // Times never go backwards.
    let ats: Vec<_> = s
        .entries
        .iter()
        .filter_map(|e| match e {
            StoryEntry::Decision { at, .. }
            | StoryEntry::StageChanged { at, .. }
            | StoryEntry::Run { at, .. }
            | StoryEntry::ReviewRound { at, .. }
            | StoryEntry::OwnerAction { at, .. }
            | StoryEntry::ChangeRequest { at, .. } => parse_time(at),
        })
        .collect();
    assert!(ats.windows(2).all(|w| w[0] <= w[1]));

    let labels: Vec<_> = s
        .cost_by_run
        .iter()
        .map(|c| (c.label.as_str(), c.usd))
        .collect();
    assert_eq!(
        labels,
        [("Implement", 1.0), ("Review 1 ×2", 1.0), ("Fix 1", 0.0)]
    );
    assert_eq!(s.cost_usd, 2.0);
    assert!(s.right_now.is_empty());
    assert_eq!(
        s.next,
        NextStep {
            kind: NextStepKind::Fix,
            owner_asked: true,
            merge_after_approval: true,
            risky: false
        }
    );
    // The newest worker report (the fix) said nothing: only the review's.
    assert_eq!(s.acceptance.indices, [1]);
    assert_eq!(
        s.acceptance_items.iter().map(|a| a.met).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(s.loop_rounds.is_empty());
    assert!(matches!(
        task_story(&db, "missing", Utc::now()),
        Err(FactoryError::NotFound { .. })
    ));
}

// ----- compatibility -----

#[test]
fn an_overview_row_from_before_the_health_fields_still_parses() {
    // A row as the previous release serialized it.
    let old = r#"{"factory_id":"f","name":"F","status":"active","lead_workspace_id":"w",
        "running_agents":1,"awaiting_approval":0,"open_owner_actions":2,
        "today":{"turns":3,"cost":1.5,"estimated_cost":0.0,"unpriced_turns":0,"tokens":10}}"#;
    let row: crate::factory::insights::FactoryOverviewRow = serde_json::from_str(old).unwrap();
    assert_eq!((row.running_agents, row.open_owner_actions), (1, 2));
    assert_eq!(row.health, None);
    assert_eq!((row.needs_you, row.done, row.total), (0, 0, 0));
    assert_eq!((row.lanes_busy, row.capacity_left), (0, 0));
    assert_eq!(row.repository_id, "");
    assert!(row.done_per_day.is_empty() && row.paused_seconds.is_none());
    // The snapshot the overview builds on still parses without the newest
    // fields too.
    let snap = r#"{"factory_id":"f","name":"F","status":"active","lead_workspace_id":"w",
        "lead_session_id":null,"stages":[],"active_runs":[],"open_owner_actions":[],
        "open_owner_actions_total":0,"recent_decisions":[],
        "spend":{"allowed":true,"blocked_by":null,"status":"active","active_workers":0,
                 "max_workers":2,"capacity_left":2,"spent_usd":0.0,"budget_usd":null}}"#;
    let snap: FactoryStatusSnapshot = serde_json::from_str(snap).unwrap();
    assert!(!snap.never_started);
    // An overview with only its required fields parses (a newer app may
    // add more; an older one may lack the defaulted ones).
    let minimal = r#"{"factory_id":"f","name":"F","status":"paused",
        "health":{"kind":"paused"},"lead":{"state":"stopped"}}"#;
    let o: FactoryOverview = serde_json::from_str(minimal).unwrap();
    assert_eq!(o.health.kind, HealthKind::Paused);
    assert_eq!(o.health.detail, HealthDetail::default());
    assert!(o.lanes.is_empty());
    assert!(o.decisions.is_empty());
    assert_eq!((o.lanes_busy, o.capacity_left, o.full_since), (0, 0, None));
    assert!(o.task_cost_usd.is_empty());
    // A need item and a story from before the round-two fields.
    let need: NeedItem = serde_json::from_str(r#"{"kind":"approval"}"#).unwrap();
    assert!(!need.merge_after_approval && !need.budget_reached);
    assert_eq!(need.body, None);
    let story = r#"{"task_id":"t","factory_id":"f","title":"T","stage":"backlog",
        "risk":"routine","next":{"kind":"implement","owner_asked":true}}"#;
    let story: TaskStory = serde_json::from_str(story).unwrap();
    assert!(!story.truncated && story.entries.is_empty());
}

// ----- review round two -----

#[test]
fn a_budget_hold_reads_as_budget_and_another_action_as_waiting_on_you() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let next = add_task(&db, &f, "next");
    let run = start(&db, &f, &t, RoleKind::Implement, "w1");
    db.upsert_turn_usage(&usage("m1", &format!("s-{}", run.id), Some(60.10)))
        .unwrap();
    settle_run(&db, &run.id, completed(worker(&[]))).unwrap();
    let mut with_budget = db.get_factory(&f.id).unwrap().unwrap();
    with_budget.budget_usd = Some(60.0);
    let f = db.update_factory(&with_budget).unwrap().unwrap();

    // The real paths: a refused spawn opens the budget action, and the
    // wake's hold check records the hold (and would open it too).
    assert!(matches!(
        plan_run(&db, plan(&f, Some(&next), RoleKind::Implement)),
        Err(FactoryError::SpawnRefused(_))
    ));
    let (hold, _) = crate::factory::budget_hold::observe(&db, &f).unwrap();
    assert!(hold.is_some());

    let o = overview(&db, &f);
    assert_eq!(o.needs_you.len(), 1, "the budget action is still listed");
    assert!(o.needs_you[0].budget_reached);
    assert_eq!(o.health.kind, HealthKind::Budget);
    assert_eq!(
        (o.health.detail.spent_usd, o.health.detail.budget_usd),
        (Some(60.10), Some(60.0))
    );

    // Something else for the owner: waiting on you, counting only that.
    add_owner_action(&db, &f.id, Some(&next.id), "Pick a library").unwrap();
    let o = overview(&db, &f);
    assert_eq!(o.needs_you.len(), 2);
    assert_eq!(o.health.kind, HealthKind::WaitingOnYou);
    assert_eq!(o.health.detail.count, Some(1));
}

#[test]
fn workers_busy_counts_worker_runs_and_a_review_takes_no_slot() {
    // Two reviews running, max_workers 2: no worker slot taken.
    let (db, f) = db_with_factory();
    let (a, b) = (add_task(&db, &f, "a"), add_task(&db, &f, "b"));
    add_task(&db, &f, "waiting");
    let in_review = |t: &FactoryTask, ws: &str| {
        let i = start(&db, &f, t, RoleKind::Implement, ws);
        settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
        move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
        start(&db, &f, t, RoleKind::Review, ws)
    };
    in_review(&a, "w1");
    in_review(&b, "w2");
    let o = overview(&db, &f);
    assert_eq!(
        (o.workers_busy, o.lanes_busy, o.max_workers, o.capacity_left),
        (0, 2, 2, 2)
    );
    assert_eq!(o.full_since, None);
    assert!(
        !o.up_next.iter().any(|n| n.waits_on == WaitsOn::Slot),
        "two reviews leave both worker slots free"
    );

    // Two implement runs beside one review: full, and three lanes.
    let (db, f) = db_with_factory();
    let (a, c, d) = (
        add_task(&db, &f, "a"),
        add_task(&db, &f, "c"),
        add_task(&db, &f, "d"),
    );
    let i = start(&db, &f, &a, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    move_task(&db, &a.id, TaskStage::InReview, None).unwrap();
    start(&db, &f, &a, RoleKind::Review, "w1");
    start(&db, &f, &c, RoleKind::Implement, "w2");
    let last = start(&db, &f, &d, RoleKind::Implement, "w3");
    let o = overview(&db, &f);
    assert_eq!((o.workers_busy, o.lanes_busy, o.capacity_left), (2, 3, 0));
    // Full since the second implement run was planned.
    assert_eq!(
        o.full_since,
        Some(parse_time(&last.created_at).unwrap().to_rfc3339())
    );
    assert!(o.full_seconds.is_some());
    let row = &crate::factory::insights::factories_overview(&db, t0()).unwrap()[0];
    assert_eq!(
        (row.workers_busy, row.lanes_busy, row.capacity_left),
        (2, 3, 0)
    );
    assert_eq!(row.repository_id, f.repository_id);
}

#[test]
fn full_since_replays_when_the_last_slot_filled() {
    let at = |m: i64| t0() + Duration::minutes(m);
    let run = |id: &str, kind: RoleKind, from: i64, to: Option<i64>| -> FactoryRun {
        serde_json::from_value(serde_json::json!({
            "id": id, "factory_id": "f", "role": "r", "role_kind": kind,
            "status": if to.is_some() { "completed" } else { "running" },
            "created_at": at(from).to_rfc3339(),
            "finished_at": to.map(|t| at(t).to_rfc3339()),
        }))
        .unwrap()
    };
    // a 0..; b 5..10; c 10.. (b's settle and c's plan at one instant: still
    // full from 5); a review never counts.
    let runs = [
        run("a", RoleKind::Implement, 0, None),
        run("b", RoleKind::Fix, 5, Some(10)),
        run("c", RoleKind::Implement, 10, None),
        run("r", RoleKind::Review, 1, None),
    ];
    assert_eq!(full_since(&runs, 2), Some(at(10)));
    // A gap: b settled at 8, c planned at 10.
    let gap = [
        run("a", RoleKind::Implement, 0, None),
        run("b", RoleKind::Fix, 5, Some(8)),
        run("c", RoleKind::Implement, 10, None),
    ];
    assert_eq!(full_since(&gap, 2), Some(at(10)));
    assert_eq!(full_since(&gap, 3), None, "not full");
    assert_eq!(full_since(&gap, 0), None, "no slots: never 'full since'");
}

#[test]
fn a_question_carries_what_the_run_asked() {
    let (db, f) = db_with_factory();
    let (q, quiet) = (add_task(&db, &f, "q"), add_task(&db, &f, "quiet"));
    let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    let run = plan_ok(&db, &f, Some(&q), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", &session).unwrap();
    db.insert_chat_message(&crate::db::test_support::make_chat_msg(
        &db,
        "m1",
        "w1",
        crate::model::ChatRole::Assistant,
        &format!("Which database should I use?\n{}", "x".repeat(400)),
    ))
    .unwrap();
    set_attention(&db, &run.id, true).unwrap();
    // A run with nothing in its session keeps the note's text.
    let other = start(&db, &f, &quiet, RoleKind::Implement, "w2");
    set_attention(&db, &other.id, true).unwrap();

    let o = overview(&db, &f);
    let summary = |id: &str| {
        o.needs_you
            .iter()
            .find(|n| n.run_id.as_deref() == Some(id))
            .unwrap()
            .summary
            .clone()
    };
    assert_eq!(summary(&run.id), "Which database should I use?");
    assert_eq!(summary(&other.id), "Run needs attention");
}

#[test]
fn an_approval_says_whether_approving_merges() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let i = start(&db, &f, &t, RoleKind::Implement, "w1");
    settle_run(&db, &i.id, completed(worker(&[]))).unwrap();
    move_task(&db, &t.id, TaskStage::InReview, None).unwrap();
    move_task(&db, &t.id, TaskStage::AwaitingApproval, None).unwrap();
    add_owner_action(&db, &f.id, Some(&t.id), "Approve t").unwrap();
    add_owner_action(&db, &f.id, None, "Something else").unwrap();
    let flags = |o: &FactoryOverview| {
        o.needs_you
            .iter()
            .map(|n| (n.kind, n.merge_after_approval))
            .collect::<Vec<_>>()
    };
    assert!(flags(&overview(&db, &f)).iter().all(|(_, m)| !m));
    let mut g = db.get_factory(&f.id).unwrap().unwrap();
    g.permissions.merge_after_approval = true;
    let f = db.update_factory(&g).unwrap().unwrap();
    let got = flags(&overview(&db, &f));
    assert!(got.contains(&(NeedKind::Approval, true)));
    assert!(
        got.contains(&(NeedKind::Action, false)),
        "only approvals merge"
    );
}

#[test]
fn task_costs_cover_the_tasks_not_done() {
    let (db, f) = db_with_factory();
    let (busy, idle, done) = (
        add_task(&db, &f, "busy"),
        add_task(&db, &f, "idle"),
        add_task(&db, &f, "done"),
    );
    let d = plan_ok(&db, &f, Some(&done), RoleKind::Implement);
    let d = mark_running(&db, &d.id, "w3", "s-done").unwrap();
    db.upsert_turn_usage(&usage("m3", "s-done", Some(2.0)))
        .unwrap();
    settle_run(&db, &d.id, completed(worker(&[]))).unwrap();
    move_task(&db, &done.id, TaskStage::InReview, None).unwrap();
    move_task(&db, &done.id, TaskStage::AwaitingApproval, None).unwrap();
    move_task(&db, &done.id, TaskStage::Done, None).unwrap();
    let r = start(&db, &f, &busy, RoleKind::Implement, "w1");
    db.upsert_turn_usage(&usage("m1", &format!("s-{}", r.id), Some(1.25)))
        .unwrap();
    // An unpriced turn adds no entry.
    let u = start(&db, &f, &idle, RoleKind::Implement, "w2");
    db.upsert_turn_usage(&usage("m2", &format!("s-{}", u.id), None))
        .unwrap();

    let o = overview(&db, &f);
    assert_eq!(
        o.task_cost_usd.into_iter().collect::<Vec<_>>(),
        [(busy.id.clone(), 1.25)]
    );
    let (by_run, spent) =
        crate::factory::usage::run_costs(&db, &f, &db.list_factory_runs(&f.id).unwrap()).unwrap();
    assert!(
        !by_run.contains_key(&u.id),
        "a run with only unpriced turns is absent"
    );
    assert_eq!(spent, 3.25);
}

#[test]
fn a_long_story_keeps_its_newest_entries() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let n = STORY_ENTRY_LIMIT + 5;
    for i in 0..n {
        record_decision(&db, &f.id, Some(&t.id), &format!("decision {i}")).unwrap();
    }
    let s = task_story(&db, &t.id, Utc::now()).unwrap();
    assert!(s.truncated);
    assert_eq!(s.entries.len(), STORY_ENTRY_LIMIT);
    let StoryEntry::Decision { summary, .. } = s.entries.last().unwrap() else {
        panic!("{:?}", s.entries.last());
    };
    assert_eq!(
        summary,
        &format!("decision {}", n - 1),
        "the newest is kept"
    );

    let short = add_task(&db, &f, "short");
    record_decision(&db, &f.id, Some(&short.id), "one").unwrap();
    assert!(!task_story(&db, &short.id, Utc::now()).unwrap().truncated);
}

#[test]
fn a_task_done_at_midnight_yesterday_counts_for_yesterday() {
    let since = t0();
    let now = since + Duration::hours(1);
    let day = Duration::days(1);
    let done = [
        since - day,                        // 00:00:00 yesterday
        since - Duration::seconds(1),       // 23:59:59 yesterday
        since - day - Duration::seconds(1), // 23:59:59 two days back
        since,                              // today
    ];
    let p = pace(&done, &[], 0, since, now);
    assert_eq!(p.done_per_day, [0, 0, 0, 0, 1, 2, 1]);
}

#[test]
fn active_lead_handles_subagent_prompts_while_paused_budget_held_stopped_or_missing_escalates() {
    use crate::factory::lead::create_factory_with_lead;
    use crate::factory::orchestration::{AttentionPrompt, set_attention_for_prompt};

    let db = Database::open_in_memory().unwrap();
    seed(&db);
    let (f, lead_run) =
        create_factory_with_lead(&db, new_factory("lead"), Vec::new(), lead_input()).unwrap();
    let t = add_task(&db, &f, "Export CSV");
    let worker = start(&db, &f, &t, RoleKind::Implement, "w1");
    set_attention_for_prompt(
        &db,
        &worker.id,
        &AttentionPrompt {
            request_id: "req-csv".into(),
            kind: "question".into(),
            tool_name: "AskUserQuestion".into(),
            summary: "Commas or semicolons?".into(),
        },
    )
    .unwrap()
    .unwrap();

    // Active factory with healthy lead: subagent prompt is handled by the lead,
    // NOT surfaced as an owner blocker in `needs_you`.
    let o = overview(&db, &f);
    assert!(
        o.needs_you.is_empty(),
        "active lead should handle subagent prompt without escalating to owner: {:?}",
        o.needs_you
    );
    assert_eq!(o.health.kind, HealthKind::OnTrack);

    // Paused factory: lead cannot wake, so subagent prompt escalates to `needs_you`.
    pause_factory(&db, &f.id).unwrap();
    let paused = overview(&db, &f);
    assert_eq!(paused.needs_you.len(), 1);
    assert_eq!(paused.needs_you[0].kind, NeedKind::Question);
    assert_eq!(
        paused.needs_you[0].run_id.as_deref(),
        Some(worker.id.as_str())
    );
    assert_eq!(paused.needs_you[0].summary, "Commas or semicolons?");
    resume_factory(&db, &f.id).unwrap();
    assert!(overview(&db, &f).needs_you.is_empty());

    // Lead-stopped (`lead_wakes_held`): escalates to `needs_you`.
    crate::factory::lead_hold::hold_wakes(&db, &f).unwrap();
    let held = overview(&db, &f);
    assert_eq!(held.needs_you.len(), 1);
    assert_eq!(held.needs_you[0].kind, NeedKind::Question);
    crate::factory::lead_hold::release_wakes(&db, &f, "resume").unwrap();
    assert!(overview(&db, &f).needs_you.is_empty());

    // Budget-held: escalates to `needs_you`.
    let mut over = db.get_factory(&f.id).unwrap().unwrap();
    over.budget_usd = Some(1.0);
    db.update_factory(&over).unwrap();
    db.upsert_turn_usage(&usage("m-budget", &format!("s-{}", worker.id), Some(2.0)))
        .unwrap();
    let budget = overview(&db, &f);
    assert!(
        budget.needs_you.iter().any(
            |n| n.kind == NeedKind::Question && n.run_id.as_deref() == Some(worker.id.as_str())
        ),
        "budget-held factory must escalate subagent prompt to owner: {:?}",
        budget.needs_you
    );
    over.budget_usd = None;
    db.update_factory(&over).unwrap();
    assert!(overview(&db, &f).needs_you.is_empty());

    // Lead's own run needing attention STILL surfaces to `needs_you` even while active.
    set_attention(&db, &lead_run.id, true).unwrap().unwrap();
    let lead_asking = overview(&db, &f);
    assert_eq!(lead_asking.needs_you.len(), 1);
    assert_eq!(
        lead_asking.needs_you[0].run_id.as_deref(),
        Some(lead_run.id.as_str())
    );
    set_attention(&db, &lead_run.id, false).unwrap().unwrap();

    // Lead session missing: escalates subagent prompt to `needs_you`.
    crate::factory::orchestration::report_lead_session_missing(&db, &f).unwrap();
    let missing = overview(&db, &f);
    assert!(
        missing.needs_you.iter().any(
            |n| n.kind == NeedKind::Question && n.run_id.as_deref() == Some(worker.id.as_str())
        ),
        "missing lead session must escalate subagent prompt to owner: {:?}",
        missing.needs_you
    );
}

#[test]
fn an_overdue_member_prompt_is_listed_once_while_the_lead_is_live() {
    use crate::factory::lead::create_factory_with_lead;
    use crate::factory::orchestration::{AttentionPrompt, set_attention_for_prompt};
    use crate::factory::prompt_escalation::{
        DEFAULT_PROMPT_ESCALATION_SECONDS, PROMPT_ESCALATION_SETTING, claim, due,
    };

    let db = Database::open_in_memory().unwrap();
    seed(&db);
    let (f, _lead_run) =
        create_factory_with_lead(&db, new_factory("lead"), Vec::new(), lead_input()).unwrap();
    let t = add_task(&db, &f, "Export CSV");
    let worker = start(&db, &f, &t, RoleKind::Implement, "w1");
    set_attention_for_prompt(
        &db,
        &worker.id,
        &AttentionPrompt {
            request_id: "req-csv".into(),
            kind: "question".into(),
            tool_name: "AskUserQuestion".into(),
            summary: "Commas or semicolons?".into(),
        },
    )
    .unwrap()
    .unwrap();
    let at = |now: DateTime<Utc>| factory_overview(&db, &f.id, now - Duration::hours(1), now);
    let waiting = |o: &FactoryOverview| {
        o.needs_you
            .iter()
            .filter(|n| n.run_id.as_deref() == Some(worker.id.as_str()))
            .count()
    };

    // Before the threshold the lead has it.
    assert_eq!(waiting(&at(Utc::now() + Duration::seconds(60)).unwrap()), 0);

    // Past it, the live lead notwithstanding, the owner sees it: once.
    let late = Utc::now() + Duration::seconds(DEFAULT_PROMPT_ESCALATION_SECONDS + 1);
    let o = at(late).unwrap();
    assert_eq!(waiting(&o), 1, "{:?}", o.needs_you);
    let item = o
        .needs_you
        .iter()
        .find(|n| n.run_id.as_deref() == Some(worker.id.as_str()))
        .unwrap();
    assert_eq!(item.kind, NeedKind::Question);
    assert_eq!(item.summary, "Commas or semicolons?");
    assert_eq!(o.health.kind, HealthKind::WaitingOnYou);

    // Escalated, it stays listed once; with the factory paused (the lead
    // cannot handle prompts) it is still one item, not two.
    assert!(claim(&db, &due(&db, &f.id, late, Some(300)).unwrap()[0], late).unwrap());
    assert_eq!(waiting(&at(late).unwrap()), 1);
    pause_factory(&db, &f.id).unwrap();
    assert_eq!(waiting(&at(late).unwrap()), 1);
    resume_factory(&db, &f.id).unwrap();

    // Threshold 0: escalation off, but the escalated prompt stays listed
    // until it is cleared.
    db.set_app_setting(PROMPT_ESCALATION_SETTING, "0").unwrap();
    assert_eq!(waiting(&at(late).unwrap()), 1);

    // Cleared by anyone: gone.
    set_attention(&db, &worker.id, false).unwrap().unwrap();
    assert_eq!(waiting(&at(late).unwrap()), 0);
}

/// The column counts (the phone's lane counts) cover every task once,
/// blocked ones in their column, and add up to `total`.
#[test]
fn stage_counts_count_every_task_in_its_column() {
    use crate::model::factory_overview::StageCounts;
    let (db, f) = db_with_factory();
    let stages = [
        TaskStage::Backlog,
        TaskStage::Backlog,
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
        TaskStage::Done,
        TaskStage::Done,
        TaskStage::Done,
    ];
    for (i, stage) in stages.iter().enumerate() {
        force_stage(&db, &add_task(&db, &f, &format!("t{i}")), *stage);
    }
    let blocked = add_task(&db, &f, "blocked");
    set_blocked(&db, &blocked.id, "waiting on design").unwrap();
    let o = overview(&db, &f);
    assert_eq!(
        o.stage_counts,
        StageCounts {
            backlog: 3,
            in_flight: 1,
            in_review: 1,
            awaiting_approval: 1,
            done: 3,
        }
    );
    let c = o.stage_counts;
    assert_eq!(
        c.backlog + c.in_flight + c.in_review + c.awaiting_approval + c.done,
        o.total
    );
    // A payload from an app that predates the field still reads.
    let mut wire = serde_json::to_value(&o).unwrap();
    wire.as_object_mut().unwrap().remove("stage_counts");
    let old: FactoryOverview = serde_json::from_value(wire).unwrap();
    assert_eq!(old.stage_counts, StageCounts::default());
}

#[test]
fn overview_decisions_are_newest_first_untruncated_and_split_reason() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "Auth");
    let long_text = format!(
        "First paragraph: {}\nSecond line kept in full.",
        "a".repeat(220)
    );
    let long_with_reason = format!("{long_text}\n\nReason: {}", "because ".repeat(30).trim());

    for i in 1..=12 {
        let body = if i == 12 {
            long_with_reason.as_str()
        } else {
            "short decision"
        };
        let task_id = (i == 12).then_some(t.id.as_str());
        record_decision(&db, &f.id, task_id, body).unwrap();
    }

    let o = overview(&db, &f);
    // All 12 decisions are returned (not capped at SNAPSHOT_DECISIONS = 10), newest first.
    let seqs: Vec<i64> = o.decisions.iter().map(|d| d.seq.unwrap()).collect();
    assert_eq!(seqs, (1..=12).rev().collect::<Vec<_>>());

    let newest = &o.decisions[0];
    assert_eq!(newest.task_id.as_deref(), Some(t.id.as_str()));
    assert_eq!(newest.text, long_text);
    assert_eq!(newest.reason.as_deref(), Some("because ".repeat(30).trim()));
    assert_eq!(o.decisions[1].reason, None);
    assert_eq!(o.decisions[1].text, "short decision");
}

#[test]
fn needs_you_carries_full_untruncated_body_alongside_one_line_summary() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "Env setup");
    let long_first_line = format!(
        "Add the new variables to apps/ssk-web/.env.example. Names: {}",
        (1..=12)
            .map(|i| format!("NATS_CONFIG_VAR_{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    assert!(long_first_line.chars().count() > SUMMARY_CHARS);
    let full_action = format!("{long_first_line}\n\nKeep the existing entries untouched.");
    let action = add_owner_action(&db, &f.id, None, &full_action).unwrap();

    // Also verify a long multi-line question preserves its full body.
    let asking = start(&db, &f, &t, RoleKind::Implement, "w1");
    let full_question = format!(
        "Should we migrate the existing rows? {}\nOption A: backfill in place\nOption B: lazy read",
        "context ".repeat(25).trim()
    );
    crate::factory::orchestration::set_attention_for_prompt(
        &db,
        &asking.id,
        &crate::factory::orchestration::AttentionPrompt {
            request_id: "req-1".into(),
            kind: "question".into(),
            tool_name: "AskUserQuestion".into(),
            summary: full_question.clone(),
        },
    )
    .unwrap();

    let o = overview(&db, &f);
    let action_need = o
        .needs_you
        .iter()
        .find(|n| n.event_id == Some(action.id))
        .unwrap();
    assert!(action_need.summary.ends_with('…'));
    assert_eq!(action_need.summary.chars().count(), SUMMARY_CHARS);
    assert_eq!(action_need.body.as_deref(), Some(full_action.as_str()));

    let question_need = o
        .needs_you
        .iter()
        .find(|n| n.run_id.as_deref() == Some(asking.id.as_str()))
        .unwrap();
    assert!(question_need.summary.ends_with('…'));
    assert_eq!(question_need.summary.chars().count(), SUMMARY_CHARS);
    assert_eq!(question_need.body.as_deref(), Some(full_question.as_str()));
}
