//! Sending through the mailbox when answers are unclear or refused
//! (#1304): a post that may be stored stays withdrawable, reasons for
//! devices left out, the sent list's merge, a withdraw racing a share, the
//! fetch cap against the fetch rate, and the receive gate on documents.
#![cfg(not(windows))]

use std::sync::Arc;
use std::time::Duration;

use super::client::Device;
use super::fake::FakePhoenix;
use super::fake_mailbox::PostScript;
use super::fake_pages::ListGate;
use super::share::{
    acked, append_device, db_path, device_d, documents_root, drain, enable_mailbox, forge, id_of,
    received, share, write_doc,
};
use super::teams::{platform, sean};
use super::{device_a, device_b, device_c, identity};
use crate::db::Database;
use crate::relay::device_log::DeviceKind;
use crate::relay::encoding::now_ms;
use crate::relay::share::{ShareError, ShareTarget, records};

/// Sean with two more desktops, "Laptop" (C) and "Office" (D).
async fn sean_with_desktops(phoenix: &FakePhoenix) -> Device {
    enable_mailbox(phoenix);
    let (a, sean_id) = sean(phoenix).await;
    append_device(phoenix, sean_id, &device_c(), DeviceKind::Desktop, "Laptop");
    append_device(phoenix, sean_id, &device_d(), DeviceKind::Desktop, "Office");
    a
}

fn script(phoenix: &FakePhoenix, answers: &[PostScript]) {
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .post_answers
        .extend(answers.iter().copied());
}

fn held(phoenix: &FakePhoenix) -> usize {
    phoenix.relay.lock().mailbox_fake.items.len()
}

async fn try_share(a: &Device, doc: &str) -> Result<crate::relay::share::Shared, ShareError> {
    a.client
        .share_document(
            &db_path(a),
            &documents_root(a),
            doc,
            None,
            ShareTarget::OwnDevices,
            None,
        )
        .await
}

async fn only_send(a: &Device) -> crate::relay::share::SendView {
    let list = a.client.shares(&db_path(a)).await.unwrap();
    assert_eq!(list.sends.len(), 1);
    list.sends.into_iter().next().unwrap()
}

/// The relay stored the item but answered a `5xx`, or a `201` that is not
/// the protocol's: the identical bytes go again, and the relay's answer
/// to them confirms the item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unclear_answer_is_resolved_by_the_identical_resend() {
    for answer in [PostScript::StoredThen(503), PostScript::StoredMalformed] {
        let phoenix = FakePhoenix::start().await;
        let a = sean_with_desktops(&phoenix).await;
        script(&phoenix, &[answer]);
        let doc = write_doc(&a, "Mine", "<p>mine</p>");
        let shared = try_share(&a, &doc).await.unwrap();
        assert!(shared.send_id.is_some(), "{answer:?}");
        assert_eq!(shared.sent_to.len(), 2);
        assert!(shared.missed.is_empty());
        assert_eq!(phoenix.relay.lock().mailbox_fake.post_calls, 2);
        assert_eq!(held(&phoenix), 1);
        assert_eq!(only_send(&a).await.row.state, "posted");
    }
}

/// The answer is lost and the resend is refused (`429`): the item may be
/// stored. The share fails as unconfirmed but names its send, which is
/// listed as `unconfirmed`, and withdrawing it deletes the stored item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_answer_then_a_refusal_is_unconfirmed_and_withdrawable() {
    let phoenix = FakePhoenix::start().await;
    let a = sean_with_desktops(&phoenix).await;
    script(
        &phoenix,
        &[PostScript::Lost, PostScript::Refuse(429, "rate_limited")],
    );
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let err = try_share(&a, &doc).await.unwrap_err();
    let ShareError::Unconfirmed { send_id } = &err else {
        panic!("{err:?}")
    };
    assert_eq!(err.code(), "share_unconfirmed");
    assert_eq!(held(&phoenix), 1, "the relay holds the item");
    let send = only_send(&a).await;
    assert_eq!(&send.row.send_id, send_id);
    assert_eq!(send.row.state, "posted", "the sent list shows it stored");

    let w = a
        .client
        .withdraw_share(&db_path(&a), send_id)
        .await
        .unwrap();
    assert_eq!(w.items_withdrawn, 1);
    assert_eq!(held(&phoenix), 0, "nothing survives the withdraw");
    assert_eq!(only_send(&a).await.row.state, "withdrawn");
}

/// The same, with the relay's sent list unreadable: the send stays
/// `unconfirmed` (not `posted`, not `failed`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unconfirmed_send_is_listed_as_such() {
    let phoenix = FakePhoenix::start().await;
    let a = sean_with_desktops(&phoenix).await;
    script(
        &phoenix,
        &[PostScript::Lost, PostScript::Refuse(429, "rate_limited")],
    );
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    try_share(&a, &doc).await.unwrap_err();
    let rows = {
        let db = Database::open(&db_path(&a)).unwrap();
        let own = a.client.own_account().unwrap();
        records::list_sends(&db, phoenix.relay.origin.as_str(), own).unwrap()
    };
    assert_eq!(rows[0].state, "unconfirmed");
}

/// The reseal path (§21.6 retry rule): the first item is refused for one
/// device; the reseal's answer is lost and its resend refused. The reseal
/// may be stored, so the share is unconfirmed and withdrawable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reseal_whose_answer_is_lost_is_withdrawable() {
    let phoenix = FakePhoenix::start().await;
    let a = sean_with_desktops(&phoenix).await;
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .not_reachable
        .insert(id_of(&device_d()));
    script(
        &phoenix,
        &[PostScript::Lost, PostScript::Refuse(429, "rate_limited")],
    );
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let err = try_share(&a, &doc).await.unwrap_err();
    let ShareError::Unconfirmed { send_id } = err else {
        panic!("{err:?}")
    };
    assert_eq!(held(&phoenix), 1);
    a.client
        .withdraw_share(&db_path(&a), &send_id)
        .await
        .unwrap();
    assert_eq!(held(&phoenix), 0);
}

/// With a reseal stored as the first item failed, a send counts each
/// device once and reads `withdrawn` after a withdraw (reviewer probe 3).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resealed_send_counts_recipients_once() {
    let phoenix = FakePhoenix::start().await;
    let a = sean_with_desktops(&phoenix).await;
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .not_reachable
        .insert(id_of(&device_d()));
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    for _ in 0..3 {
        let shared = share(&a, &doc, ShareTarget::OwnDevices).await;
        let id = shared.send_id.clone().unwrap();
        let list = a.client.shares(&db_path(&a)).await.unwrap();
        let s = list.sends.iter().find(|s| s.row.send_id == id).unwrap();
        assert_eq!((s.row.state.as_str(), s.row.recipients), ("posted", 1));
        a.client.withdraw_share(&db_path(&a), &id).await.unwrap();
        let list = a.client.shares(&db_path(&a)).await.unwrap();
        let s = list.sends.iter().find(|s| s.row.send_id == id).unwrap();
        assert_eq!((s.row.state.as_str(), s.row.recipients), ("withdrawn", 1));
    }
}

/// When the reseal is refused too, only the devices the relay named get
/// its code; the others were simply not sent to (reviewer probe 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_reseal_names_only_the_devices_the_relay_named() {
    let phoenix = FakePhoenix::start().await;
    let a = sean_with_desktops(&phoenix).await;
    let sean_id = a.client.own_account().unwrap();
    let e = identity([0xe1; 32], [0xe2; 32]);
    append_device(&phoenix, sean_id, &e, DeviceKind::Desktop, "Den");
    {
        let mut st = phoenix.relay.lock();
        st.mailbox_fake.not_reachable.insert(id_of(&device_d()));
        st.mailbox_fake.full.insert(id_of(&e));
    }
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let shared = share(&a, &doc, ShareTarget::OwnDevices).await;
    let mut missed: Vec<(String, String)> = shared
        .missed
        .iter()
        .map(|m| (m.device_name.clone().unwrap(), m.reason.clone()))
        .collect();
    missed.sort();
    assert_eq!(
        missed,
        vec![
            ("Den".to_string(), "mailbox_full".to_string()),
            ("Laptop".to_string(), "not_sent".to_string()),
            ("Office".to_string(), "not_reachable".to_string()),
        ]
    );
    assert_eq!(shared.send_id, None, "nothing was stored");
}

/// `mailbox_full` alone: the device is named and nothing is resent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_mailbox_is_reported() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    append_device(
        &phoenix,
        sean_id,
        &device_c(),
        DeviceKind::Desktop,
        "Laptop",
    );
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .full
        .insert(id_of(&device_c()));
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let shared = share(&a, &doc, ShareTarget::OwnDevices).await;
    assert_eq!(shared.send_id, None);
    assert_eq!(shared.missed.len(), 1);
    assert_eq!(shared.missed[0].reason, "mailbox_full");
    assert_eq!(phoenix.relay.lock().mailbox_fake.post_calls, 1);
}

/// An expiry of 0, or above the relay's limit, is refused before anything
/// is sent, with the limit in words.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_expiry_outside_the_limit_is_refused() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().discovery["limits"]["mailbox_max_expiry_seconds"] =
        serde_json::json!(43_200);
    let a = sean_with_desktops(&phoenix).await;
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    for expiry in [0, 43_201] {
        let err = a
            .client
            .share_document(
                &db_path(&a),
                &documents_root(&a),
                &doc,
                None,
                ShareTarget::OwnDevices,
                Some(expiry),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_expiry");
        assert_eq!(
            err.to_string(),
            "the expiry must be between 1 second and 12 hours"
        );
    }
    assert_eq!(phoenix.relay.lock().mailbox_fake.post_calls, 0);
}

/// A withdraw of an item the relay no longer holds (`404`) still marks it
/// withdrawn, and counts nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withdraw_answered_not_found_marks_the_send_withdrawn() {
    let phoenix = FakePhoenix::start().await;
    let a = sean_with_desktops(&phoenix).await;
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let shared = share(&a, &doc, ShareTarget::OwnDevices).await;
    phoenix.relay.lock().mailbox_fake.withdraw_not_found = true;
    let w = a
        .client
        .withdraw_share(&db_path(&a), shared.send_id.as_deref().unwrap())
        .await
        .unwrap();
    assert_eq!((w.items_withdrawn, w.pending_deliveries), (0, 0));
    assert_eq!(only_send(&a).await.row.state, "withdrawn");
}

/// A withdraw waits for a share in flight: it cannot run between the post
/// and the row the post's answer updates, so `withdrawn` is never undone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_withdraw_waits_for_a_share_in_flight() {
    let phoenix = FakePhoenix::start().await;
    let a = Arc::new(sean_with_desktops(&phoenix).await);
    let gate = Arc::new(ListGate {
        arrived: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    phoenix.relay.lock().mailbox_fake.post_gate = Some(Arc::clone(&gate));
    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let sharing = {
        let a = Arc::clone(&a);
        tokio::spawn(async move { share(&a, &doc, ShareTarget::OwnDevices).await })
    };
    gate.arrived.notified().await;
    // The row exists, `posting`, while the post is in flight.
    let send_id = {
        let db = Database::open(&db_path(&a)).unwrap();
        let own = a.client.own_account().unwrap();
        records::list_sends(&db, phoenix.relay.origin.as_str(), own).unwrap()[0]
            .send_id
            .clone()
    };
    let withdrawing = {
        let a = Arc::clone(&a);
        let id = send_id.clone();
        tokio::spawn(async move { a.client.withdraw_share(&db_path(&a), &id).await })
    };
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        !withdrawing.is_finished(),
        "the withdraw waits for the share"
    );
    phoenix.relay.lock().mailbox_fake.post_gate = None;
    gate.release.notify_one();
    let shared = sharing.await.unwrap();
    assert_eq!(shared.send_id.as_deref(), Some(send_id.as_str()));
    let w = withdrawing.await.unwrap().unwrap();
    assert_eq!(w.items_withdrawn, 1);
    assert_eq!(held(&phoenix), 0);
    assert_eq!(only_send(&a).await.row.state, "withdrawn");
}

/// A late `posted` never undoes `withdrawn` or `failed`.
#[test]
fn an_item_state_only_moves_forward() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("claudette.db")).unwrap();
    let origin = "https://relay.example.com";
    let own = uuid::Uuid::new_v4();
    let thread = records::thread_for(&db, origin, own, "doc", &ShareTarget::OwnDevices).unwrap();
    let item = uuid::Uuid::new_v4();
    records::insert_item(
        &db,
        &records::NewItem {
            origin,
            item_id: item,
            thread: &thread.id,
            send_id: "s",
            doc_version: 1,
            recipients: 1,
            created_at: 1,
            expires_at: 2,
        },
    )
    .unwrap();
    assert!(records::set_item_state(&db, origin, &item, "withdrawn").unwrap());
    assert!(!records::set_item_state(&db, origin, &item, "posted").unwrap());
    assert!(!records::set_item_state(&db, origin, &item, "failed").unwrap());
    assert_eq!(
        records::list_sends(&db, origin, own).unwrap()[0].state,
        "withdrawn"
    );
}

/// A `429` with a short `retry_after` is the fetch rate: the item is left
/// for a later listing. One past the item's cap is dropped as unreadable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fetch_rate_is_not_the_fetch_cap() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let item = forge(&origin, &device_b(), kim);
    let id = item.header.item_id;
    {
        let mut st = phoenix.relay.lock();
        st.mailbox_fake.inject(item);
        st.mailbox_fake.fetch_rate_limited = true;
    }
    drain(&a).await;
    assert!(!acked(&phoenix, id), "left for later");
    // The cap: three fetches already made (by an earlier run).
    {
        let mut st = phoenix.relay.lock();
        st.mailbox_fake.fetch_rate_limited = false;
        st.mailbox_fake.fetches.insert((id, id_of(&device_a())), 3);
    }
    drain(&a).await;
    assert!(acked(&phoenix, id), "dropped as unreadable");
    assert!(received(&a).is_empty());
}

/// `429 fetch_limit` is the item's cap whatever its `retry_after`; a relay
/// from before it answers the cap with `rate_limited`, told apart by a
/// `retry_after` past the rate's window; a short one from such a relay is
/// taken as the rate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fetch_limit_is_the_cap_and_older_relays_are_told_apart() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let me = id_of(&device_a());
    let spent = |phoenix: &FakePhoenix, legacy: bool, retry_after: u64| {
        let item = forge(&origin, &device_b(), kim);
        let id = item.header.item_id;
        let mut st = phoenix.relay.lock();
        st.mailbox_fake.inject(item);
        st.mailbox_fake.fetches.insert((id, me), 3);
        st.mailbox_fake.legacy_fetch_cap = legacy;
        st.mailbox_fake.cap_retry_after = Some(retry_after);
        id
    };

    // This relay: `fetch_limit`, even with a short `retry_after`.
    let id = spent(&phoenix, false, 30);
    drain(&a).await;
    assert!(acked(&phoenix, id), "fetch_limit drops the item");
    assert_eq!(
        phoenix.relay.lock().mailbox_fake.fetches[&(id, me)],
        4,
        "one fetch"
    );

    // An older relay: `rate_limited` with the time to expiry.
    let id = spent(&phoenix, true, 3_600);
    drain(&a).await;
    assert!(acked(&phoenix, id), "a long retry_after is the cap");

    // An older relay, a short `retry_after`: the rate, left for later.
    let id = spent(&phoenix, true, 30);
    drain(&a).await;
    assert!(!acked(&phoenix, id), "taken as the rate");
    assert!(received(&a).is_empty());
}

/// After the fetch rate stops a listing, the worker lists again once its
/// `retry_after` has passed, without waiting for a push or a reconnect.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_fetch_rate_schedules_the_next_listing() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let ids: Vec<_> = (0..2)
        .map(|_| {
            let item = forge(&origin, &device_b(), kim);
            let id = item.header.item_id;
            phoenix.relay.lock().mailbox_fake.inject(item);
            id
        })
        .collect();
    {
        let mut st = phoenix.relay.lock();
        st.mailbox_fake.fetch_rate_limited = true;
        st.mailbox_fake.rate_retry_after = Some(1);
    }
    drain(&a).await;
    assert!(
        ids.iter().all(|id| !acked(&phoenix, *id)),
        "stopped by the rate"
    );
    let listed = phoenix.relay.lock().mailbox_fake.pending_calls;
    phoenix.relay.lock().mailbox_fake.fetch_rate_limited = false;
    // No push, no request: the worker's own timer lists again.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ids.iter().all(|id| acked(&phoenix, *id)) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no listing after retry_after"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(phoenix.relay.lock().mailbox_fake.pending_calls > listed);
    assert_eq!(received(&a).len(), 2);
}

/// Against an older relay, an item whose cap is spent and which expires
/// within the rate's window looks like the rate. It is skipped, and the
/// listing goes on to the next item.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_relays_spent_item_does_not_stall_the_listing() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let spent = forge(&origin, &device_b(), kim);
    let spent_id = spent.header.item_id;
    let next = forge(&origin, &device_b(), kim);
    let next_id = next.header.item_id;
    {
        let mut st = phoenix.relay.lock();
        st.mailbox_fake.inject(spent);
        st.mailbox_fake.inject(next);
        st.mailbox_fake
            .fetches
            .insert((spent_id, id_of(&device_a())), 3);
        st.mailbox_fake.legacy_fetch_cap = true;
        st.mailbox_fake.cap_retry_after = Some(30);
    }
    drain(&a).await;
    assert!(!acked(&phoenix, spent_id), "skipped, left to expire");
    assert!(acked(&phoenix, next_id), "the next item still opens");
    assert_eq!(received(&a).len(), 1);
}

/// D94: a desktop with documents switched off takes no item: nothing is
/// fetched or acknowledged, so the account's other desktops still get it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_desktop_without_documents_leaves_items_alone() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    Database::open(&db_path(&a))
        .unwrap()
        .set_app_setting(crate::documents::settings::ENABLED_KEY, "false")
        .unwrap();
    let item = forge(&phoenix.relay.origin, &device_b(), kim);
    let id = item.header.item_id;
    phoenix.relay.lock().mailbox_fake.inject(item);
    let pending_calls = phoenix.relay.lock().mailbox_fake.pending_calls;
    drain(&a).await;
    let st = phoenix.relay.lock();
    assert_eq!(
        st.mailbox_fake.pending_calls, pending_calls,
        "not even listed"
    );
    assert!(st.mailbox_fake.fetches.is_empty());
    assert!(!st.mailbox_fake.acks.iter().any(|(i, _)| *i == id));
}

/// The expiry sweep keeps a replay record until its `retain_until`.
#[test]
fn the_sweep_keeps_a_replay_record_until_retain_until() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("claudette.db")).unwrap();
    let origin = "https://relay.example.com";
    let item = uuid::Uuid::new_v4();
    let until = now_ms() + 60_000;
    records::record_seen(&db, origin, &item, until).unwrap();
    records::sweep_expired(&db, until - 1).unwrap();
    assert!(records::seen(&db, origin, &item, until).unwrap(), "kept");
    records::sweep_expired(&db, until).unwrap();
    assert!(
        records::seen(&db, origin, &item, until).unwrap(),
        "kept at retain_until"
    );
    records::sweep_expired(&db, until + 1).unwrap();
    assert!(!records::seen(&db, origin, &item, 0).unwrap(), "gone after");
}
