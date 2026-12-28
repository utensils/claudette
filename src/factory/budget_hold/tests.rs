use super::*;
use crate::factory::journal::{complete_owner_action, list_open_owner_actions};
use crate::factory::runs::{can_spawn, plan_run};
use crate::factory::state::{
    FactorySettingsPatch, get_factory, pause_factory, update_factory_settings,
};
use crate::factory::test_support::*;
use crate::model::RoleKind;

/// Give the factory a lead session, a budget and that much spend.
fn spend(db: &Database, factory: &Factory, budget: Option<f64>, spent: f64) -> Factory {
    db.conn()
        .execute(
            "UPDATE factories SET budget_usd = ?2, lead_session_id = 'lead-s' WHERE id = ?1",
            rusqlite::params![factory.id, budget],
        )
        .unwrap();
    db.conn().execute("DELETE FROM turn_usage", []).unwrap();
    let mut u = usage("m-spend", "lead-s", Some(spent));
    u.created_at = (chrono::Utc::now() + chrono::Duration::seconds(5)).to_rfc3339();
    db.upsert_turn_usage(&u).unwrap();
    get_factory(db, &factory.id).unwrap()
}

fn set_budget(db: &Database, factory: &Factory, budget: Option<f64>) -> Factory {
    update_factory_settings(
        db,
        &factory.id,
        FactorySettingsPatch {
            budget_usd: Some(budget),
            ..Default::default()
        },
    )
    .unwrap()
}

/// Claim the final wake while the factory is held for `hold`'s budget:
/// whether this call got it.
fn claim(db: &Database, factory_id: &str, hold: &OverBudget) -> bool {
    match claim_final_wake(db, factory_id, hold).unwrap() {
        FinalWakeClaim::Claimed => true,
        FinalWakeClaim::Taken => false,
        FinalWakeClaim::Stale => panic!("the factory is not held for {hold:?}"),
    }
}

fn hold_of(db: &Database, factory: &Factory) -> Option<OverBudget> {
    holds(factory, &can_spawn(db, &factory.id).unwrap())
}

#[test]
fn spend_at_the_budget_holds_and_no_budget_never_does() {
    let (db, f) = db_with_factory();
    // No budget: never, whatever was spent.
    let f = spend(&db, &f, None, 1_000.0);
    assert_eq!(observe(&db, &f).unwrap(), (None, false));
    assert_eq!(count(&db, "factory_events"), 1, "only factory_created");

    let f = spend(&db, &f, Some(10.0), 9.99);
    assert_eq!(hold_of(&db, &f), None);
    // At the budget counts, as it does for the spawn gate.
    let f = spend(&db, &f, Some(10.0), 10.0);
    assert_eq!(
        hold_of(&db, &f),
        Some(OverBudget {
            spent_usd: 10.0,
            budget_usd: 10.0
        })
    );
    assert!(!can_spawn(&db, &f.id).unwrap().allowed);

    // A paused factory reports "not active" first; the hold is still seen.
    let paused = pause_factory(&db, &f.id).unwrap();
    assert!(hold_of(&db, &paused).is_some());
    // An ended factory sends no wakes: nothing is held.
    let ended = crate::factory::lead::archive_factory_with_lead(&db, &f.id).unwrap();
    assert_eq!(hold_of(&db, &ended), None);
    assert_eq!(observe(&db, &ended).unwrap(), (None, false));
}

#[test]
fn the_owner_action_is_opened_once_per_budget_value() {
    let (db, f) = db_with_factory();
    let f = spend(&db, &f, Some(10.0), 12.0);
    let (hold, began) = observe(&db, &f).unwrap();
    assert!(hold.is_some() && began);
    let open = list_open_owner_actions(&db, &f.id).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(
        open[0].data,
        Some(serde_json::json!({ "event": BUDGET_REACHED }))
    );
    assert!(
        open[0].body.contains("$12.00 spent of $10.00")
            && open[0].body.contains("the lead is no longer woken"),
        "{}",
        open[0].body
    );

    // Seen again, however often: nothing more.
    for _ in 0..3 {
        assert_eq!(observe(&db, &f).unwrap(), (hold, false));
    }
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
    // The owner closes it without raising the budget: it is not re-opened.
    complete_owner_action(&db, &f.id, open[0].id, "seen").unwrap();
    assert_eq!(observe(&db, &f).unwrap(), (hold, false));
    assert!(list_open_owner_actions(&db, &f.id).unwrap().is_empty());

    // A higher budget, reached in turn, is a new hold with a new action.
    let f = set_budget(&db, &f, Some(20.0));
    assert_eq!(observe(&db, &f).unwrap(), (None, false));
    let f = spend(&db, &f, Some(20.0), 20.0);
    assert!(observe(&db, &f).unwrap().1);
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
    assert_eq!(
        db.list_factory_notes(&f.id, BUDGET_HOLD_STARTED)
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn a_refused_plan_and_the_hold_share_one_owner_action() {
    let (db, f) = db_with_factory();
    let f = spend(&db, &f, Some(1.0), 1.0);
    let t = add_task(&db, &f, "t");
    assert!(plan_run(&db, plan(&f, Some(&t), RoleKind::Implement)).is_err());
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
    // The hold begins (its note is new) without a second action.
    assert!(observe(&db, &f).unwrap().1);
    assert!(plan_run(&db, plan(&f, Some(&t), RoleKind::Implement)).is_err());
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
}

#[test]
fn the_final_wake_is_claimed_once_per_budget_value_across_connections() {
    let (_dir, path, f) = file_db_with_factory();
    let f = spend(&open(&path), &f, Some(10.0), 11.0);
    let hold = hold_of(&open(&path), &f).unwrap();
    assert!(!final_wake_claimed(&open(&path), &f.id, &hold).unwrap());
    assert!(claim(&open(&path), &f.id, &hold));
    // A fresh connection (the app restarted): still claimed.
    let db = open(&path);
    assert!(final_wake_claimed(&db, &f.id, &hold).unwrap());
    assert!(!claim(&db, &f.id, &hold));
    // More spend at the same budget is the same crossing.
    let f = spend(&db, &f, Some(10.0), 50.0);
    let later = hold_of(&db, &f).unwrap();
    assert!(!claim(&db, &f.id, &later));

    // Raised and reached again: a new claim. The old value stays claimed.
    let f = spend(&db, &f, Some(60.0), 60.0);
    let raised = hold_of(&db, &f).unwrap();
    assert!(!final_wake_claimed(&db, &f.id, &raised).unwrap());
    assert!(claim(&db, &f.id, &raised));
    assert!(!claim(&db, &f.id, &raised));
    assert!(final_wake_claimed(&db, &f.id, &later).unwrap());
}

#[test]
fn racing_claims_send_one_final_wake() {
    let (_dir, path, f) = file_db_with_factory();
    let f = spend(&open(&path), &f, Some(10.0), 10.0);
    let hold = hold_of(&open(&path), &f).unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let (path, id, barrier) = (path.clone(), f.id.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = open(&path);
                barrier.wait();
                (
                    observe(&db, &get_factory(&db, &id).unwrap()).unwrap().1,
                    claim(&db, &id, &hold),
                )
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|(began, _)| *began).count(), 1);
    assert_eq!(results.iter().filter(|(_, claimed)| *claimed).count(), 1);
    let db = open(&path);
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
    assert_eq!(
        db.list_factory_notes(&f.id, BUDGET_FINAL_WAKE)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_failed_send_gives_the_claim_back_a_bounded_number_of_times() {
    let (db, f) = db_with_factory();
    let f = spend(&db, &f, Some(10.0), 10.0);
    let hold = hold_of(&db, &f).unwrap();
    for attempt in 1..FINAL_WAKE_ATTEMPTS {
        assert!(claim(&db, &f.id, &hold), "{attempt}");
        assert!(unclaim_final_wake(&db, &f.id, &hold).unwrap(), "{attempt}");
        assert!(!final_wake_claimed(&db, &f.id, &hold).unwrap());
    }
    // The last attempt's claim stands whatever its send did.
    assert!(claim(&db, &f.id, &hold));
    assert!(!unclaim_final_wake(&db, &f.id, &hold).unwrap());
    assert!(final_wake_claimed(&db, &f.id, &hold).unwrap());
    assert!(!claim(&db, &f.id, &hold));
}

#[test]
fn the_snapshot_says_when_the_budget_holds_the_wakes() {
    let (db, f) = db_with_factory();
    let held = |db: &Database| {
        crate::factory::status::factory_status(db, &f.id)
            .unwrap()
            .budget_wakes_held
    };
    assert!(!held(&db));
    let f = spend(&db, &f, Some(5.0), 4.0);
    assert!(!held(&db));
    spend(&db, &f, Some(5.0), 5.0);
    assert!(held(&db));
    // Reading the snapshot writes nothing.
    assert!(list_open_owner_actions(&db, &f.id).unwrap().is_empty());
    set_budget(&db, &f, None);
    assert!(!held(&db));
    // A snapshot stored before the field existed still reads.
    let mut json =
        serde_json::to_value(crate::factory::status::factory_status(&db, &f.id).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("budget_wakes_held");
    let old: crate::model::FactoryStatusSnapshot = serde_json::from_value(json).unwrap();
    assert!(!old.budget_wakes_held);
}

#[test]
fn the_final_notice_names_the_figures_and_tells_the_lead_to_stop() {
    let text = final_wake_notice(&OverBudget {
        spent_usd: 10.257,
        budget_usd: 10.0,
    });
    assert!(
        text.starts_with("<budget_reached>\nBudget reached: $10.26 spent of $10.00.")
            && text.ends_with("\n</budget_reached>"),
        "{text}"
    );
    for part in [
        "No run can be planned",
        "no further update will reach you until the owner raises the budget",
        "record where things stand",
        "stop",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
}

/// The claim reads the budget again in its own transaction: a hold read
/// before the owner raised, cleared or changed the budget claims nothing,
/// so no "budget reached" wake is sent for a budget that no longer holds.
#[test]
fn a_claim_for_a_budget_that_no_longer_holds_claims_nothing() {
    let (db, f) = db_with_factory();
    let f = spend(&db, &f, Some(10.0), 12.0);
    let stale = hold_of(&db, &f).unwrap();
    let notes = |db: &Database| {
        db.list_factory_notes(&f.id, BUDGET_FINAL_WAKE)
            .unwrap()
            .len()
    };

    for budget in [Some(50.0), None] {
        set_budget(&db, &f, budget);
        assert_eq!(
            claim_final_wake(&db, &f.id, &stale).unwrap(),
            FinalWakeClaim::Stale,
            "{budget:?}"
        );
    }
    // Changed to another value that is still not enough: stale too; the
    // claim belongs to the new value.
    let f = set_budget(&db, &f, Some(11.0));
    assert_eq!(
        claim_final_wake(&db, &f.id, &stale).unwrap(),
        FinalWakeClaim::Stale
    );
    assert_eq!(notes(&db), 0);
    assert!(claim(&db, &f.id, &hold_of(&db, &f).unwrap()));
    // A paused factory is still held; an ended one is not.
    let f = set_budget(&db, &f, Some(10.0));
    pause_factory(&db, &f.id).unwrap();
    assert!(claim(&db, &f.id, &stale));
    assert_eq!(notes(&db), 2);
}

/// Raising or clearing the budget so the factory is no longer over it
/// closes the open "budget reached" action, as Claudette: it is not the
/// owner's completion, so it approves nothing and wakes nobody.
#[test]
fn a_budget_change_that_ends_the_hold_closes_its_owner_action() {
    use crate::factory::owner_review::{BUDGET_RAISED_REASON, is_system_closure};
    use crate::model::FactoryEventKind;
    for raised_to in [Some(50.0), None] {
        let (db, f) = db_with_factory();
        let f = spend(&db, &f, Some(10.0), 12.0);
        assert!(observe(&db, &f).unwrap().1);
        let ask = list_open_owner_actions(&db, &f.id).unwrap().remove(0);
        // Another action of the owner's is none of this.
        let other =
            crate::factory::journal::add_owner_action(&db, &f.id, None, "Rotate the key").unwrap();

        // Still not enough: the hold goes on and so does its action.
        let f = set_budget(&db, &f, Some(12.0));
        assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 2);
        // A change to something else leaves it alone too.
        update_factory_settings(
            &db,
            &f.id,
            FactorySettingsPatch {
                goal: Some("G2".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 2);

        let f = set_budget(&db, &f, raised_to);
        let open = list_open_owner_actions(&db, &f.id).unwrap();
        assert_eq!(
            open.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![other.id],
            "{raised_to:?}"
        );
        let done: Vec<_> = db
            .list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == FactoryEventKind::OwnerActionDone)
            .collect();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].body, BUDGET_RAISED_REASON);
        assert_eq!(
            done[0].data,
            Some(serde_json::json!({ "action_id": ask.id, "reason": BUDGET_RAISED_REASON }))
        );
        assert!(is_system_closure(Some(BUDGET_RAISED_REASON)));
        // Changing the budget again closes nothing more.
        set_budget(&db, &f, Some(99.0));
        assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
    }
}

/// The settings change and the closure are one transaction: if the
/// closure cannot be written, the budget is not changed either.
#[test]
fn the_budget_change_and_the_closure_are_all_or_none() {
    let (db, f) = db_with_factory();
    let f = spend(&db, &f, Some(10.0), 12.0);
    observe(&db, &f).unwrap();
    db.conn()
        .execute_batch(
            "CREATE TEMP TRIGGER fail_done BEFORE INSERT ON factory_events
             WHEN NEW.kind = 'owner_action_done'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    let raised = update_factory_settings(
        &db,
        &f.id,
        FactorySettingsPatch {
            budget_usd: Some(Some(50.0)),
            ..Default::default()
        },
    );
    assert!(raised.is_err());
    assert_eq!(get_factory(&db, &f.id).unwrap().budget_usd, Some(10.0));
    assert_eq!(list_open_owner_actions(&db, &f.id).unwrap().len(), 1);
}
