use super::*;
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::test_support::*;
use crate::model::RoleKind;

fn closed() -> MembershipSnapshot {
    MembershipSnapshot::default()
}

#[test]
fn before_the_first_load_every_answer_is_yes() {
    let m = Membership::default();
    assert!(!m.is_loaded());
    assert!(m.may_have_run("any"));
    assert!(m.may_be_open());
    assert!(m.may_have_any_run());
}

#[test]
fn a_database_with_no_factory_says_no_to_everything() {
    let db = Database::open_in_memory().unwrap();
    let m = Membership::default();
    m.load(&db).unwrap();
    assert!(m.is_loaded());
    assert!(!m.may_have_run("s"));
    assert!(!m.may_be_open());
    assert!(!m.may_have_any_run());
}

#[test]
fn the_snapshot_holds_open_factories_and_the_sessions_of_unsettled_runs() {
    let (db, f) = db_with_factory();
    let task = add_task(&db, &f, "a");
    let live = plan_ok(&db, &f, Some(&task), RoleKind::Implement);
    mark_running(&db, &live.id, "w1", "live").unwrap();
    let other = add_task(&db, &f, "b");
    let done = plan_ok(&db, &f, Some(&other), RoleKind::Implement);
    mark_running(&db, &done.id, "w2", "done").unwrap();
    settle_run(&db, &done.id, RunOutcome::Failed { error: "x".into() }).unwrap();

    let snap = snapshot(&db).unwrap();
    assert!(snap.open_factory && snap.any_run);
    assert_eq!(snap.run_sessions, ["live"]);

    let m = Membership::default();
    m.load(&db).unwrap();
    assert!(m.may_have_run("live"));
    assert!(
        !m.may_have_run("done"),
        "a settled run needs no bookkeeping"
    );
    assert!(!m.may_have_run("ordinary"));
    assert!(m.may_be_open() && m.may_have_any_run());
}

#[test]
fn a_bound_session_is_a_member_before_its_run_is_written() {
    let m = Membership::default();
    m.load_with(|| Ok(closed())).unwrap();
    assert!(!m.may_have_run("s") && !m.may_have_any_run());
    m.bind("s");
    assert!(m.may_have_run("s"));
    assert!(m.may_have_any_run());
    // A later load that misses it (the run settled) never removes it.
    m.load_with(|| Ok(closed())).unwrap();
    assert!(m.may_have_run("s"));
}

#[test]
fn a_creation_makes_a_factory_open_until_a_quiet_load_says_otherwise() {
    let m = Membership::default();
    m.load_with(|| Ok(closed())).unwrap();
    assert!(!m.may_be_open());
    let creating = m.begin_create();
    assert!(m.may_be_open());
    // A load while it is in progress cannot turn it off.
    m.load_with(|| Ok(closed())).unwrap();
    assert!(m.may_be_open());
    drop(creating);
    assert!(m.may_be_open(), "the factory it wrote is open");
    // The factory ended: the next load turns it off.
    m.load_with(|| Ok(closed())).unwrap();
    assert!(!m.may_be_open());
}

#[test]
fn a_load_whose_read_missed_a_creation_that_has_since_finished_keeps_open() {
    let m = Membership::default();
    m.load_with(|| Ok(closed())).unwrap();
    // The read runs before the creation commits; the creation then starts
    // and finishes before the load stores its answer.
    m.load_with(|| {
        let snap = closed();
        drop(m.begin_create());
        Ok(snap)
    })
    .unwrap();
    assert!(m.may_be_open());
}

#[test]
fn a_failed_load_changes_nothing() {
    let m = Membership::default();
    assert!(
        m.load_with(|| Err(crate::factory::FactoryError::Invalid("x".into())))
            .is_err()
    );
    assert!(!m.is_loaded() && m.may_have_run("s") && m.may_be_open());
}

#[test]
fn completing_the_last_factory_closes_it_and_keeps_its_sessions() {
    let (db, f) = db_with_factory();
    let lead = plan_ok(&db, &f, None, RoleKind::Lead);
    mark_running(&db, &lead.id, "lead", "lead-session").unwrap();
    let m = Membership::default();
    m.load(&db).unwrap();
    assert!(m.may_be_open() && m.may_have_run("lead-session"));
    crate::factory::lead::complete_factory_with_lead(&db, &f.id).unwrap();
    m.load(&db).unwrap();
    assert!(!m.may_be_open());
    assert!(m.may_have_any_run(), "its runs still list their tools");
    assert!(m.may_have_run("lead-session"));
}
