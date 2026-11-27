use super::*;
use crate::factory::test_support::*;

#[test]
fn a_stop_holds_wakes_once_and_a_message_or_resume_releases_them() {
    let (db, f) = db_with_factory();
    assert!(!wakes_held(&db, &f.id).unwrap());
    // Releasing what is not held writes nothing.
    assert!(!release_wakes(&db, &f, "message").unwrap());

    assert!(hold_wakes(&db, &f).unwrap());
    assert!(wakes_held(&db, &f.id).unwrap());
    // A second stop records nothing more: one note for the board.
    assert!(!hold_wakes(&db, &f).unwrap());
    let held: Vec<_> = db.list_factory_notes(&f.id, LEAD_WAKES_HELD).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].body, HELD_BODY);

    assert!(release_wakes(&db, &f, "message").unwrap());
    assert!(!wakes_held(&db, &f.id).unwrap());
    assert!(!release_wakes(&db, &f, "resume").unwrap());

    // Held again by the next stop.
    assert!(hold_wakes(&db, &f).unwrap());
    assert!(wakes_held(&db, &f.id).unwrap());
    assert!(release_wakes(&db, &f, "resume").unwrap());
    assert!(!wakes_held(&db, &f.id).unwrap());
}

#[test]
fn racing_stops_record_one_hold() {
    let (_dir, path, f) = file_db_with_factory();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let (path, f, barrier) = (path.clone(), f.clone(), barrier.clone());
            std::thread::spawn(move || {
                let db = open(&path);
                barrier.wait();
                hold_wakes(&db, &f).unwrap()
            })
        })
        .collect();
    let won = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|w| *w)
        .count();
    assert_eq!(won, 1);
    assert_eq!(
        open(&path)
            .list_factory_notes(&f.id, LEAD_WAKES_HELD)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn the_snapshot_shows_the_hold_only_while_the_factory_can_wake() {
    let (db, f) = db_with_factory();
    hold_wakes(&db, &f).unwrap();
    assert!(
        crate::factory::status::factory_status(&db, &f.id)
            .unwrap()
            .lead_wakes_held
    );
    crate::factory::state::complete_factory(&db, &f.id).unwrap();
    assert!(
        !crate::factory::status::factory_status(&db, &f.id)
            .unwrap()
            .lead_wakes_held
    );
}
