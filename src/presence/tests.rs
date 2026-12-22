use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::remote_access::scope::Scope;

fn report(ws: &str) -> PresenceReport {
    PresenceReport {
        workspace_id: ws.into(),
        chat_session_id: None,
        typing: false,
        in_terminal: false,
    }
}

fn guest(role: Role) -> CallerContext {
    CallerContext::relay_session(
        "s-1",
        "Kim's laptop",
        role,
        Arc::new(Scope::Machine),
        "dev",
        "acct",
    )
    .with_account_identity("FP", Some("Kim".into()), false)
}

#[test]
fn a_report_shows_until_it_expires() {
    let mut board = PresenceBoard::new();
    let t0 = Instant::now();
    assert_eq!(board.report("a", None, report("w1"), t0), vec!["w1"]);
    assert_eq!(board.snapshot("w1", t0).participants.len(), 1);
    assert!(board.snapshot("w2", t0).participants.is_empty());
    // The same report again changes nothing.
    assert!(board.report("a", None, report("w1"), t0).is_empty());
    assert!(
        board
            .expire(t0 + PRESENCE_TTL - Duration::from_millis(1))
            .is_empty()
    );
    assert_eq!(board.expire(t0 + PRESENCE_TTL), vec!["w1"]);
    assert!(
        board
            .snapshot("w1", t0 + PRESENCE_TTL)
            .participants
            .is_empty()
    );
    assert!(board.is_empty());
}

#[test]
fn moving_to_another_workspace_updates_both() {
    let mut board = PresenceBoard::new();
    let t0 = Instant::now();
    board.report("a", None, report("w1"), t0);
    let t1 = t0 + MIN_PUBLISH_GAP;
    assert_eq!(board.report("a", None, report("w2"), t1), vec!["w1", "w2"]);
    assert!(board.snapshot("w1", t1).participants.is_empty());
    let t2 = t1 + MIN_PUBLISH_GAP;
    assert_eq!(board.leave("a", t2), vec!["w2"]);
    assert!(board.leave("a", t2).is_empty());
}

#[test]
fn typing_fades_without_new_keystrokes() {
    let mut board = PresenceBoard::new();
    let t0 = Instant::now();
    let typing = PresenceReport {
        typing: true,
        ..report("w1")
    };
    board.report("a", None, typing, t0);
    assert!(board.snapshot("w1", t0).participants[0].typing);
    let later = t0 + TYPING_TTL;
    assert_eq!(board.expire(later), vec!["w1"]);
    let p = &board.snapshot("w1", later).participants[0];
    assert!(!p.typing, "typing cleared, still present");
}

#[test]
fn what_a_role_cannot_do_is_dropped() {
    let full = PresenceReport {
        typing: true,
        in_terminal: true,
        ..report("w1")
    };
    let viewer = full.clone().clamp_to(Some(Role::Viewer));
    assert!(!viewer.typing && !viewer.in_terminal);
    let collaborator = full.clone().clamp_to(Some(Role::Collaborator));
    assert!(collaborator.typing && !collaborator.in_terminal);
    let operator = full.clone().clamp_to(Some(Role::Operator));
    assert!(operator.typing && operator.in_terminal);
    assert_eq!(full.clone().clamp_to(None), full);
}

#[test]
fn reports_need_a_workspace() {
    assert!(PresenceReport::from_params(&json!({})).is_err());
    assert!(PresenceReport::from_params(&json!({"workspace_id": ""})).is_err());
    let r =
        PresenceReport::from_params(&json!({"workspace_id": "w", "chat_session_id": ""})).unwrap();
    assert_eq!(r.chat_session_id, None);
}

#[test]
fn guests_get_an_opaque_key_from_their_session() {
    let key = participant_key(&guest(Role::Viewer));
    assert!(key.starts_with("p-"));
    assert!(!key.contains("s-1"));
    assert_ne!(key, LOCAL_PARTICIPANT);
}

#[test]
fn a_remote_report_uses_the_callers_identity_not_its_params() {
    let published = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&published);
    let hub = PresenceHub::new(move |p| sink.lock().unwrap().push(p.clone()));
    let caller = guest(Role::Collaborator);
    let db = crate::db::test_support::setup_db_with_workspace();
    let out = serve_remote_call(
        &hub,
        Some(&db),
        &caller,
        "presence.update",
        &json!({
            "workspace_id": "w1",
            "typing": true,
            "in_terminal": true,
            "key": "local",
            "author": null,
        }),
    )
    .unwrap();
    assert_eq!(out["you"], participant_key(&caller));
    let p = &out["presence"]["participants"][0];
    assert_eq!(p["key"], participant_key(&caller));
    assert_eq!(p["author"]["account_fingerprint"], "FP");
    assert_eq!(p["typing"], true);
    // Collaborators are never shown in a terminal.
    assert_eq!(p["in_terminal"], false);
    assert_eq!(published.lock().unwrap().len(), 1);

    serve_remote_call(&hub, Some(&db), &caller, "presence.leave", &json!({})).unwrap();
    assert!(hub.snapshot("w1").participants.is_empty());
    // Leaving right after a report is held back like a report, and the
    // next sweep publishes it.
    assert_eq!(published.lock().unwrap().len(), 1);
    let now = Instant::now();
    let changed = hub.board().expire(now);
    hub.publish_changed(changed, now);
    assert_eq!(published.lock().unwrap().len(), 2);
    assert!(published.lock().unwrap()[1].participants.is_empty());
}

#[test]
fn a_chat_outside_the_reported_workspace_is_dropped() {
    let db = crate::db::test_support::setup_db_with_workspace();
    db.insert_workspace(&crate::db::test_support::make_workspace(
        "w2", "r1", "other",
    ))
    .unwrap();
    let chat_w1 = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    let chat_w2 = db.default_session_id_for_workspace("w2").unwrap().unwrap();
    let hub = PresenceHub::new(|_| {});
    let caller = guest(Role::Viewer);
    let out = serve_remote_call(
        &hub,
        Some(&db),
        &caller,
        "presence.update",
        &json!({"workspace_id": "w1", "chat_session_id": chat_w2}),
    )
    .unwrap();
    assert!(out["presence"]["participants"][0]["chat_session_id"].is_null());
    let out = serve_remote_call(
        &hub,
        Some(&db),
        &caller,
        "presence.update",
        &json!({"workspace_id": "w1", "chat_session_id": chat_w1}),
    )
    .unwrap();
    assert_eq!(
        out["presence"]["participants"][0]["chat_session_id"],
        chat_w1
    );
}

#[tokio::test(start_paused = true)]
async fn the_hub_expires_reports_and_publishes_the_change() {
    let published = Arc::new(Mutex::new(Vec::<WorkspacePresence>::new()));
    let sink = Arc::clone(&published);
    let hub = PresenceHub::new(move |p| sink.lock().unwrap().push(p.clone()));
    let db = crate::db::test_support::setup_db_with_workspace();
    hub.report("a", None, report("w1"), &db).unwrap();
    assert_eq!(published.lock().unwrap().len(), 1);
    // The sweeper runs on the paused clock, but expiry reads Instant::now,
    // so this only checks the sweeper keeps running and stops when empty.
    tokio::time::sleep(SWEEP_INTERVAL * 2).await;
    hub.leave("a");
    // The leave may be held back (`MIN_PUBLISH_GAP` of real time); the
    // sweeper publishes it either way, then stops.
    tokio::time::sleep(SWEEP_INTERVAL * 2).await;
    let last = published.lock().unwrap().last().cloned().unwrap();
    assert!(last.participants.is_empty());
    assert!(!hub.sweeping.load(Ordering::Acquire));
}

#[test]
fn droppable_events_are_only_presence() {
    use crate::remote_access::events::is_droppable;
    assert!(is_droppable(
        &json!({"event": PRESENCE_EVENT, "payload": {}})
    ));
    assert!(!is_droppable(
        &json!({"event": "agent-stream", "payload": {}})
    ));
}

#[test]
fn a_participant_reporting_in_a_loop_is_coalesced() {
    let mut board = PresenceBoard::new();
    let t0 = Instant::now();
    assert_eq!(board.report("a", None, report("w1"), t0), vec!["w1"]);
    let typing = PresenceReport {
        typing: true,
        ..report("w1")
    };
    // A change sooner than the gap is held back, not lost...
    let soon = t0 + MIN_PUBLISH_GAP / 2;
    assert!(board.report("a", None, typing.clone(), soon).is_empty());
    assert!(board.snapshot("w1", soon).participants[0].typing);
    // ...and the next sweep publishes it.
    assert_eq!(board.expire(soon), vec!["w1"]);
    assert!(board.expire(soon).is_empty());
    // A thousand reports in the gap publish nothing more.
    for i in 0..1000u32 {
        let at = t0 + MIN_PUBLISH_GAP / 2 + Duration::from_micros(u64::from(i));
        let r = PresenceReport {
            typing: i % 2 == 0,
            ..report("w1")
        };
        assert!(board.report("a", None, r, at).is_empty());
    }
    assert_eq!(board.expire(t0 + MIN_PUBLISH_GAP), vec!["w1"]);
    // Another participant is not held back by "a".
    assert_eq!(board.report("b", None, report("w1"), soon), vec!["w1"]);
}

#[test]
fn reports_with_long_ids_are_refused() {
    let long = "w".repeat(MAX_ID_LEN + 1);
    assert!(PresenceReport::from_params(&json!({ "workspace_id": long })).is_err());
    assert!(
        PresenceReport::from_params(&json!({"workspace_id": "w1", "chat_session_id": long}))
            .is_err()
    );
    assert!(
        PresenceReport::from_params(&json!({ "workspace_id": "w".repeat(MAX_ID_LEN) })).is_ok()
    );
}

#[test]
fn reports_for_unknown_workspaces_are_refused_for_everyone() {
    let db = crate::db::test_support::setup_db_with_workspace();
    let published = Arc::new(Mutex::new(Vec::<WorkspacePresence>::new()));
    let sink = Arc::clone(&published);
    let hub = PresenceHub::new(move |p| sink.lock().unwrap().push(p.clone()));
    // The host's own user...
    assert!(
        hub.report(LOCAL_PARTICIPANT, None, report("made-up"), &db)
            .is_err()
    );
    // ...and a guest, even an Owner of the whole machine.
    let err = serve_remote_call(
        &hub,
        Some(&db),
        &guest(Role::Owner),
        "presence.update",
        &json!({"workspace_id": "made-up"}),
    )
    .unwrap_err();
    assert!(err.contains("no such workspace"), "{err}");
    // A host without a database serves no presence.
    assert!(
        serve_remote_call(
            &hub,
            None,
            &guest(Role::Owner),
            "presence.update",
            &json!({"workspace_id": "w1"}),
        )
        .is_err()
    );
    assert!(published.lock().unwrap().is_empty());
    assert!(hub.snapshot("made-up").participants.is_empty());
}

#[test]
fn the_local_report_drops_a_chat_from_another_workspace() {
    let db = crate::db::test_support::setup_db_with_workspace();
    db.insert_workspace(&crate::db::test_support::make_workspace(
        "w2", "r1", "other",
    ))
    .unwrap();
    let chat_w2 = db.default_session_id_for_workspace("w2").unwrap().unwrap();
    let hub = PresenceHub::new(|_| {});
    let shown = hub
        .report(
            LOCAL_PARTICIPANT,
            None,
            PresenceReport {
                chat_session_id: Some(chat_w2),
                ..report("w1")
            },
            &db,
        )
        .unwrap();
    assert_eq!(shown.participants[0].key, LOCAL_PARTICIPANT);
    assert_eq!(shown.participants[0].chat_session_id, None);
}

#[test]
fn reporting_and_leaving_in_a_loop_stays_rate_limited() {
    let mut board = PresenceBoard::new();
    let t0 = Instant::now();
    let mut published = 0;
    for i in 0..1000u64 {
        let at = t0 + Duration::from_micros(i * 50);
        published += board.report("a", None, report("w1"), at).len();
        published += board.leave("a", at).len();
    }
    // 50 ms of churn: the first report publishes, the rest wait for a sweep.
    assert_eq!(published, 1);
    let end = t0 + Duration::from_millis(50);
    assert_eq!(board.expire(end), vec!["w1"]);
    // The gap still holds right after the sweep...
    assert!(board.report("a", None, report("w1"), end).is_empty());
    // ...and once it has passed, a gone participant is forgotten.
    assert!(board.leave("a", end).is_empty());
    let later = t0 + MIN_PUBLISH_GAP * 4;
    board.expire(later);
    assert!(board.last_publish.is_empty());
    assert!(board.is_empty());
}

#[test]
fn a_guest_looping_update_and_leave_cannot_flood_the_bus() {
    let db = crate::db::test_support::setup_db_with_workspace();
    let published = Arc::new(Mutex::new(0usize));
    let sink = Arc::clone(&published);
    let hub = PresenceHub::new(move |_| *sink.lock().unwrap() += 1);
    let caller = guest(Role::Collaborator);
    let started = Instant::now();
    for _ in 0..1000 {
        serve_remote_call(
            &hub,
            Some(&db),
            &caller,
            "presence.update",
            &json!({"workspace_id": "w1"}),
        )
        .unwrap();
        serve_remote_call(&hub, Some(&db), &caller, "presence.leave", &json!({})).unwrap();
    }
    let elapsed = started.elapsed();
    let allowed = (elapsed.as_millis() / MIN_PUBLISH_GAP.as_millis()) as usize + 1;
    let count = *published.lock().unwrap();
    assert!(
        count <= allowed,
        "{count} events in {elapsed:?}, at most {allowed} allowed"
    );
}
