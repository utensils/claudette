//! Receiving when the sender's identity is in question (#1304, D93): an
//! identity change or a log that does not check out leaves items on the
//! relay, unopened and unacknowledged, until the log checks out again or
//! the user accepts the new identity; and a received document's trust
//! follows the identity it was opened under, never a later one.
#![cfg(not(windows))]

use uuid::Uuid;

use super::client::{Device, add_record};
use super::fake::FakePhoenix;
use super::share::{acked, db_path, drain, enable_mailbox, forge, id_of, next_received, received};
use super::teams::{contact, platform, wait_teams};
use super::{device_a, device_b, device_mallory};
use crate::relay::device_log::LogEntry;
use crate::relay::mailbox::ItemUpload;
use crate::relay::teams::ContactStatus;

fn kim_log(phoenix: &FakePhoenix, kim: Uuid) -> Vec<LogEntry> {
    phoenix.relay.lock().accounts[&kim].1.clone()
}

fn serve(phoenix: &FakePhoenix, kim: Uuid, log: Option<Vec<LogEntry>>) {
    let mut st = phoenix.relay.lock();
    match log {
        Some(l) => {
            st.served_logs.insert(kim, l);
        }
        None => {
            st.served_logs.remove(&kim);
        }
    }
}

pub(super) fn inject(phoenix: &FakePhoenix, item: ItemUpload) -> Uuid {
    let id = item.header.item_id;
    phoenix.relay.lock().mailbox_fake.inject(item);
    id
}

pub(super) fn fetches(phoenix: &FakePhoenix, item: Uuid) -> u32 {
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .fetches
        .get(&(item, id_of(&device_a())))
        .copied()
        .unwrap_or(0)
}

fn pinned_root(a: &Device, kim: Uuid) -> [u8; 32] {
    a.client.pin(kim).unwrap().unwrap().root()
}

/// The relay serves a new root for Kim (Mallory's). Kim's item stays on
/// the relay without a fetch, the contact shows the identity change, the
/// pin is kept; once the old log is served again it opens. Then the user
/// accepts a new identity, and an item from Kim's old device is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_identity_change_leaves_items_until_reverified() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let before = pinned_root(&a, kim);

    let m = device_mallory();
    let new_root = add_record(kim, &m, &m, 0, [0; 32], "Kim's Mac");
    serve(&phoenix, kim, Some(vec![new_root.clone()]));
    let first = inject(&phoenix, forge(&origin, &device_b(), kim));
    drain(&a).await;
    assert!(!acked(&phoenix, first), "left on the relay");
    assert_eq!(fetches(&phoenix, first), 0, "no fetch spent");
    assert!(received(&a).is_empty());
    assert_eq!(pinned_root(&a, kim), before, "the pin is kept");
    wait_teams(&a, "Kim's identity change", |s| {
        contact(s, kim).is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
    })
    .await;

    // The relay serves Kim's real log again: the item opens.
    serve(&phoenix, kim, None);
    let mut rx = a.client.received_documents();
    drain(&a).await;
    next_received(&mut rx).await;
    assert!(acked(&phoenix, first));
    assert_eq!(received(&a).len(), 1);

    // Mallory's root again; this time the user accepts it.
    serve(&phoenix, kim, Some(vec![new_root]));
    let second = inject(&phoenix, forge(&origin, &device_b(), kim));
    drain(&a).await;
    assert!(!acked(&phoenix, second));
    let s = wait_teams(&a, "Kim's identity change", |s| {
        contact(s, kim).is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
    })
    .await;
    let ContactStatus::IdentityChanged {
        new_fingerprint, ..
    } = contact(&s, kim).unwrap().status.clone()
    else {
        unreachable!()
    };
    a.client
        .reverify_contact(kim, &new_fingerprint)
        .await
        .unwrap();
    assert_eq!(pinned_root(&a, kim), m.public_identity().ed25519_public);
    // Kim's old device is not in the accepted identity: dropped.
    drain(&a).await;
    assert!(acked(&phoenix, second));
    assert_eq!(received(&a).len(), 1, "nothing more stored");
}

/// The relay appends Mallory to Kim's real log with a record Mallory signed
/// herself. The log fails validation: neither Mallory's item nor Kim's
/// genuine one is opened, stored or acknowledged, and the pin is kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_that_fails_validation_leaves_items_and_the_pin() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let pin_before = a.client.pin(kim).unwrap().unwrap();

    let mut log = kim_log(&phoenix, kim);
    let last = log.last().unwrap();
    let m = device_mallory();
    log.push(add_record(
        kim,
        &m,
        &m,
        last.seq + 1,
        last.hash(),
        "Mallory",
    ));
    serve(&phoenix, kim, Some(log));
    let mallory_item = inject(&phoenix, forge(&origin, &m, kim));
    let kim_item = inject(&phoenix, forge(&origin, &device_b(), kim));
    drain(&a).await;
    for id in [mallory_item, kim_item] {
        assert!(!acked(&phoenix, id), "left on the relay");
        assert_eq!(fetches(&phoenix, id), 0);
    }
    assert!(received(&a).is_empty());
    assert_eq!(a.client.pin(kim).unwrap().unwrap(), pin_before);

    // The real log again: Kim's item opens, Mallory's is dropped.
    serve(&phoenix, kim, None);
    drain(&a).await;
    assert!(acked(&phoenix, kim_item));
    assert!(acked(&phoenix, mallory_item));
    assert_eq!(received(&a).len(), 1);
    assert_eq!(a.client.pin(kim).unwrap().unwrap(), pin_before);
}

/// `sender_trust` is worked out now from the sender's pin, but only while
/// the pin has the root the document was opened under: a comparison
/// upgrades it; an identity change, even one verified since, does not
/// vouch for a document the old identity sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sender_trust_follows_the_identity_a_document_came_from() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean, _b, kim, _team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();

    let mut rx = a.client.received_documents();
    inject(&phoenix, forge(&origin, &device_b(), kim));
    drain(&a).await;
    next_received(&mut rx).await;
    assert_eq!(received(&a)[0].sender_trust, "first_use");

    let fp = a
        .client
        .pin(kim)
        .unwrap()
        .unwrap()
        .log()
        .account_fingerprint();
    a.client.inner.pins.trust_compared(kim, &fp).unwrap();
    assert_eq!(
        received(&a)[0].sender_trust,
        "compared",
        "a comparison upgrades it"
    );

    // Kim's identity changes and Sean verifies the new key.
    let m = device_mallory();
    let new_root = add_record(kim, &m, &m, 0, [0; 32], "Kim's Mac");
    serve(&phoenix, kim, Some(vec![new_root]));
    let new_fp = m.public_identity().fingerprint.clone();
    a.client.reverify_contact(kim, &new_fp).await.unwrap();
    a.client.inner.pins.trust_compared(kim, &new_fp).unwrap();
    let doc = &received(&a)[0];
    assert_eq!(doc.sender_trust, "superseded", "{doc:?}");

    // Refused, it reads as refused; forgotten, as unpinned.
    a.client.inner.pins.refuse(kim, "test").unwrap();
    assert_eq!(received(&a)[0].sender_trust, "refused");
    a.client.inner.pins.lift_refusal(kim).unwrap();
    // A sync still under way would pin her again.
    a.client.inner.teams.synced().await;
    a.client.forget_account(kim).await.unwrap();
    assert_eq!(received(&a)[0].sender_trust, "unpinned");
    let _ = db_path(&a);
}
