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
    assert_eq!(board.report("a", None, report("w2"), t0), vec!["w1", "w2"]);
    assert!(board.snapshot("w1", t0).participants.is_empty());
    assert_eq!(board.leave("a"), vec!["w2"]);
    assert!(board.leave("a").is_empty());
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
    let out = serve_remote_call(
        &hub,
        None,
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

    serve_remote_call(&hub, None, &caller, "presence.leave", &json!({})).unwrap();
    assert!(hub.snapshot("w1").participants.is_empty());
    assert_eq!(published.lock().unwrap().len(), 2);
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
    hub.report("a", None, report("w1"));
    assert_eq!(published.lock().unwrap().len(), 1);
    // The sweeper runs on the paused clock, but expiry reads Instant::now,
    // so this only checks the sweeper keeps running and stops when empty.
    tokio::time::sleep(SWEEP_INTERVAL * 2).await;
    hub.leave("a");
    let last = published.lock().unwrap().last().cloned().unwrap();
    assert!(last.participants.is_empty());
    tokio::time::sleep(SWEEP_INTERVAL * 2).await;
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
