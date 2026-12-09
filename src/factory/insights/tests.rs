use chrono::{Duration, TimeZone};

use super::*;
use crate::db::test_support::make_chat_msg;
use crate::factory::journal::{add_owner_action, complete_owner_action};
use crate::factory::orchestration::set_attention;
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::state::{move_task, pause_factory};
use crate::factory::test_support::*;
use crate::factory::usage::factory_usage;
use crate::model::{ChatRole, Factory, RoleKind};

fn turn_at(id: &str, session: &str, cost: Option<f64>, at: &str) -> TurnUsage {
    TurnUsage {
        input_tokens: Some(10),
        output_tokens: Some(5),
        created_at: at.into(),
        ..usage(id, session, cost)
    }
}

fn with_lead_session(db: &Database, f: &Factory, session: &str) -> Factory {
    db.conn()
        .execute(
            "UPDATE factories SET lead_session_id = ?2 WHERE id = ?1",
            [f.id.as_str(), session],
        )
        .unwrap();
    db.get_factory(&f.id).unwrap().unwrap()
}

fn rfc(t: DateTime<Utc>) -> String {
    t.to_rfc3339()
}

#[test]
fn per_run_and_lead_spend_add_up_to_the_factory_total_and_bucket_by_hour() {
    let (db, f) = db_with_factory();
    let f = with_lead_session(&db, &f, "lead-s");
    let a = add_task(&db, &f, "a");
    let implement = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    mark_running(&db, &implement.id, "w1", "s-a").unwrap();
    settle_run(&db, &implement.id, RunOutcome::Stopped { reason: None }).unwrap();
    // A fix round resumes the same session: later turns belong to it.
    let fix = plan_ok(&db, &f, Some(&a), RoleKind::Fix);
    let fix = mark_running(&db, &fix.id, "w1", "s-a").unwrap();

    let started = parse_time(fix.started_at.as_deref().unwrap()).unwrap();
    let hour = Utc
        .with_ymd_and_hms(2099, 1, 1, 10, 0, 0)
        .unwrap()
        .max(started + Duration::hours(1));
    let next = hour + Duration::hours(1);
    let rows = [
        // Lead session, no lead run in this factory: lead_without_run.
        turn_at("m1", "lead-s", Some(1.0), &rfc(hour)),
        // The implement run (before the fix started).
        turn_at(
            "m2",
            "s-a",
            Some(0.5),
            &rfc(parse_time(&implement.created_at).unwrap()),
        ),
        // The fix run: one estimated, one unpriced, in the next hour.
        TurnUsage {
            cost_source: Some(CostSource::Estimated),
            ..turn_at("m3", "s-a", Some(0.25), &rfc(next + Duration::minutes(5)))
        },
        turn_at("m4", "s-a", None, &rfc(next + Duration::minutes(50))),
    ];
    for r in &rows {
        db.upsert_turn_usage(r).unwrap();
    }

    let i = factory_insights(&db, &f.id).unwrap();
    let run = |id: &str| {
        i.by_run
            .iter()
            .find(|r| r.run_id == id)
            .map(|r| r.totals.clone())
    };
    let fix_totals = run(&fix.id).unwrap();
    assert_eq!(
        (
            fix_totals.turns,
            fix_totals.cost,
            fix_totals.estimated_cost,
            fix_totals.unpriced_turns,
            fix_totals.tokens
        ),
        (2, 0.25, 0.25, 1, 30)
    );
    assert_eq!(run(&implement.id).unwrap().cost, 0.5);
    assert_eq!(
        (i.lead_without_run.turns, i.lead_without_run.cost),
        (1, 1.0)
    );
    let sum: f64 = i.by_run.iter().map(|r| r.totals.cost).sum::<f64>() + i.lead_without_run.cost;
    assert_eq!(sum, factory_usage(&db, &f.id).unwrap().spent_usd);

    let hours: Vec<(&str, i64, f64)> = i
        .spend_by_hour
        .iter()
        .filter(|p| p.hour >= hour_of(hour))
        .map(|p| (p.hour.as_str(), p.totals.turns, p.totals.cost))
        .collect();
    assert_eq!(
        hours,
        vec![
            (hour_of(hour).as_str(), 1, 1.0),
            (hour_of(next).as_str(), 2, 0.25)
        ]
    );
    assert!(hour_of(next).ends_with(":00:00Z"));
}

#[test]
fn usage_of_a_deleted_worker_workspace_still_counts() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", &session).unwrap();
    db.insert_chat_message(&make_chat_msg(&db, "m1", "w1", ChatRole::Assistant, "hi"))
        .unwrap();
    db.upsert_turn_usage(&TurnUsage {
        input_tokens: Some(3),
        output_tokens: Some(4),
        ..usage("m1", &session, Some(2.0))
    })
    .unwrap();
    settle_run(&db, &run.id, RunOutcome::Stopped { reason: None }).unwrap();

    // The production delete path the app's delete command uses.
    db.delete_workspace_with_summary("w1").unwrap();
    assert_eq!(
        db.conn()
            .query_row("SELECT COUNT(*) FROM workspaces WHERE id = 'w1'", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0,
        "workspace gone"
    );
    assert_eq!(
        db.conn()
            .query_row(
                "SELECT COUNT(*) FROM chat_messages WHERE id = 'm1'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0,
        "its messages went with it"
    );

    let i = factory_insights(&db, &f.id).unwrap();
    assert_eq!(i.by_run.len(), 1);
    assert_eq!(
        (i.by_run[0].run_id.as_str(), i.by_run[0].totals.cost),
        (run.id.as_str(), 2.0)
    );
    assert_eq!(i.by_run[0].totals.tokens, 7);
    assert_eq!(factory_usage(&db, &f.id).unwrap().spent_usd, 2.0);
    let today = factories_overview(&db, Utc::now() - Duration::hours(1)).unwrap();
    assert_eq!(today[0].today.cost, 2.0);
}

#[test]
fn a_factory_with_no_usage_has_empty_insights() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    let i = factory_insights(&db, &f.id).unwrap();
    assert!(i.by_run.is_empty() && i.spend_by_hour.is_empty());
    assert_eq!(i.lead_without_run, UsageTotals::default());
    assert!(matches!(
        factory_insights(&db, "missing"),
        Err(crate::factory::FactoryError::NotFound { .. })
    ));
}

#[test]
fn the_timeline_carries_stage_changes_attention_and_owner_actions_only() {
    let (db, f) = db_with_factory();
    let t = add_task(&db, &f, "t");
    move_task(&db, &t.id, TaskStage::InFlight, Some("go\nmore")).unwrap();
    let run = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", "s1").unwrap();
    set_attention(&db, &run.id, true).unwrap();
    set_attention(&db, &run.id, false).unwrap();
    let action = add_owner_action(&db, &f.id, Some(&t.id), "approve it").unwrap();
    complete_owner_action(&db, &f.id, action.id, "ok").unwrap();
    // Plenty of events the timeline does not draw, after the ones it does.
    for _ in 0..600 {
        db.insert_factory_event(&f.id, None, None, FactoryEventKind::Note, "n", None)
            .unwrap();
    }
    crate::factory::journal::record_decision(&db, &f.id, Some(&t.id), "a decision").unwrap();

    let i = factory_insights(&db, &f.id).unwrap();
    let kinds: Vec<TimelineKind> = i.timeline.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            TimelineKind::StageChanged,
            TimelineKind::NeedsAttention,
            TimelineKind::AttentionCleared,
            TimelineKind::OwnerAction,
            TimelineKind::OwnerActionDone,
        ]
    );
    let moved = &i.timeline[0];
    assert_eq!(
        (moved.from, moved.to, moved.summary.as_str()),
        (Some(TaskStage::Backlog), Some(TaskStage::InFlight), "go")
    );
    assert_eq!(i.timeline[1].run_id.as_deref(), Some(run.id.as_str()));
    assert_eq!(i.timeline[3].task_id.as_deref(), Some(t.id.as_str()));
    assert_eq!(i.timeline[4].action_id, Some(action.id));
}

#[test]
fn the_overview_lists_running_factories_with_agents_approvals_and_spend_since_midnight() {
    let (db, f) = db_with_factory();
    let f = with_lead_session(&db, &f, "lead-s");
    let a = add_task(&db, &f, "a");
    let b = add_task(&db, &f, "b");
    let run = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", "s-a").unwrap();
    // A queued run is not running.
    plan_ok(&db, &f, Some(&b), RoleKind::Implement);
    // b is awaiting approval with an open action; a's untagged action does not count.
    // Planning the run moved b in flight.
    for stage in [TaskStage::InReview, TaskStage::AwaitingApproval] {
        move_task(&db, &b.id, stage, None).unwrap();
    }
    add_owner_action(&db, &f.id, Some(&b.id), "approve b").unwrap();
    add_owner_action(&db, &f.id, None, "something else").unwrap();

    // After the factory's creation, so the turn just before it is in the
    // factory's scope and only the boundary leaves it out.
    let since = parse_time(&f.created_at).unwrap() + Duration::minutes(1);
    // Naive UTC, the form the app writes, on both sides of the boundary.
    let naive = |t: DateTime<Utc>| t.format("%Y-%m-%d %H:%M:%S").to_string();
    db.upsert_turn_usage(&turn_at(
        "m1",
        "lead-s",
        Some(1.0),
        &naive(since - Duration::seconds(30)),
    ))
    .unwrap();
    db.upsert_turn_usage(&turn_at(
        "m2",
        "lead-s",
        Some(2.0),
        &naive(since + Duration::minutes(1)),
    ))
    .unwrap();
    db.upsert_turn_usage(&turn_at(
        "m3",
        "s-a",
        None,
        &naive(since + Duration::minutes(2)),
    ))
    .unwrap();

    // Another factory, paused, still listed; an archived one is not.
    let other = crate::factory::state::create_factory(&db, new_factory("w3")).unwrap();
    pause_factory(&db, &other.id).unwrap();
    let gone = crate::factory::state::create_factory(&db, new_factory("w2")).unwrap();
    crate::factory::state::archive_factory(&db, &gone.id).unwrap();

    let rows = factories_overview(&db, since).unwrap();
    let ids: Vec<&str> = rows.iter().map(|r| r.factory_id.as_str()).collect();
    assert_eq!(ids, vec![f.id.as_str(), other.id.as_str()]);
    let row = &rows[0];
    assert_eq!(
        (
            row.running_agents,
            row.awaiting_approval,
            row.open_owner_actions
        ),
        (1, 1, 2)
    );
    assert_eq!(
        (row.today.turns, row.today.cost, row.today.unpriced_turns),
        (2, 2.0, 1)
    );
    assert_eq!(rows[1].status, FactoryStatus::Paused);
    assert_eq!(rows[1].today, UsageTotals::default());
}
