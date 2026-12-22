//! Sharing documents through the mailbox (§21, #1282) against the fake
//! relay: a share between two accounts through a team, the trust gate on
//! recipients (D78), what is dropped unopened (D82), forged, moved and
//! misattributed items, replay records, the sender's own desktops,
//! splitting, the retry rule, withdraw and the sent list, and that nothing
//! of it runs with the relay off.
//!
//! Documents cannot be written on Windows (D18), so neither can a share.
#![cfg(not(windows))]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use uuid::Uuid;

use super::client::{Device, add_record, start_device_with};
use super::control::Hooks;
use super::fake::FakePhoenix;
use super::teams::{platform, sean};
use super::{device_a, device_b, device_c, device_mallory, identity};
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::device_identity::{DeviceIdentity, MemoryStore};
use crate::documents::received::{ReceivedStore, root_beside};
use crate::documents::store::DocumentStore;
use crate::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
use crate::relay::control::{DepsFactory, RelayControl, code};
use crate::relay::device_log::{DeviceKind, DeviceRecord, RecordBody};
use crate::relay::encoding::{RelayOrigin, b64, now_ms};
use crate::relay::mailbox::{
    DocumentBody, ItemDelivery, ItemUpload, OpenError, Recipient, SealRequest, SenderDevice,
    seal_item,
};
use crate::relay::share::{DocumentReceived, ShareTarget, Shared, records};

pub(super) fn enable_mailbox(phoenix: &FakePhoenix) {
    phoenix.relay.lock().discovery["features"]["mailbox"] = json!(true);
}

pub(super) fn db_path(d: &Device) -> PathBuf {
    d._dir.path().join("claudette.db")
}

pub(super) fn documents_root(d: &Device) -> PathBuf {
    d._dir.path().join("documents")
}

/// A document written by an agent in workspace "fix-bug" of repository
/// "repo1", so a leak of that provenance into the payload would show.
pub(super) fn write_doc(d: &Device, title: &str, html: &str) -> String {
    let db = Database::open(&db_path(d)).unwrap();
    if db.list_repositories().unwrap().is_empty() {
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
            .unwrap();
    }
    let store = DocumentStore::new(&db, documents_root(d));
    store
        .create(
            &NewDocument {
                title: Some(title.into()),
                html: html.into(),
                description: Some("for the team".into()),
                tags: vec!["plan".into()],
                change_summary: None,
            },
            &WriteOrigin {
                source: WriteSource::Mcp,
                author: DocumentAuthor {
                    harness: Some("claude_code".into()),
                    workspace_id: Some("w1".into()),
                    repository_id: None,
                    chat_session_id: None,
                    chat_message_id: Some("m1".into()),
                },
            },
        )
        .unwrap()
        .document
        .id
}

pub(super) async fn share(d: &Device, doc: &str, target: ShareTarget) -> Shared {
    d.client
        .share_document(&db_path(d), &documents_root(d), doc, None, target, None)
        .await
        .unwrap()
}

pub(super) fn id_of(identity: &DeviceIdentity) -> [u8; 32] {
    identity.public_identity().ed25519_public
}

pub(super) fn recipient(identity: &DeviceIdentity) -> Recipient {
    let p = identity.public_identity();
    Recipient {
        device_id: p.ed25519_public,
        x25519_pub: p.x25519_public,
    }
}

pub(super) fn received(d: &Device) -> Vec<crate::documents::received::ReceivedDocument> {
    let path = db_path(d);
    let db = Database::open(&path).unwrap();
    ReceivedStore::new(&db, root_beside(&path)).list().unwrap()
}

/// An item sealed by `sender` claiming `account`, for Sean's device A.
pub(super) fn forge(origin: &RelayOrigin, sender: &DeviceIdentity, account: Uuid) -> ItemUpload {
    let now = now_ms();
    let body = DocumentBody {
        share_id: Uuid::new_v4(),
        doc_version: 1,
        title: "Forged".into(),
        description: String::new(),
        tags: Vec::new(),
        html: "<p>forged</p>".into(),
    };
    let sealed = seal_item(
        sender,
        &SealRequest {
            relay_origin: origin,
            sender_account_id: account,
            created_at: now,
            expires_at: now + 3_600_000,
            recipients: &[recipient(&device_a())],
            body: &body,
        },
    )
    .unwrap();
    ItemUpload::parse(&sealed.upload_bytes()).unwrap()
}

/// Ask Sean's worker to list the mailbox and wait for the listing.
pub(super) async fn drain(d: &Device) {
    d.client.mailbox().request_fetch();
    d.client.mailbox().fetched().await;
}

pub(super) async fn next_received(
    rx: &mut tokio::sync::broadcast::Receiver<DocumentReceived>,
) -> DocumentReceived {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("a received document")
        .unwrap()
}

pub(super) fn acked(phoenix: &FakePhoenix, item: Uuid) -> bool {
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .acks
        .contains(&(item, id_of(&device_a())))
}

/// Kim shares with the team; Sean, the only other member, receives it in
/// his own namespace with this device's rules applied, and the payload
/// carries nothing but title, description, tags, version and HTML.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_through_a_team_reaches_the_other_member() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, sean_id, b, kim_id, team) = platform(&phoenix).await;
    let mut rx = a.client.received_documents();

    let doc = write_doc(&b, "Rollout plan", "<h1>Rollout</h1>");
    let shared = share(&b, &doc, ShareTarget::Team { team_id: team }).await;
    assert!(shared.send_id.is_some());
    assert_eq!(shared.version, 1);
    assert!(shared.missed.is_empty(), "{:?}", shared.missed);
    assert_eq!(shared.sent_to.len(), 1);
    assert_eq!(shared.sent_to[0].account_id, sean_id);
    assert_eq!(shared.sent_to[0].device_id, b64(&id_of(&device_a())));
    assert!(!shared.sent_to[0].own_account);

    let notice = next_received(&mut rx).await;
    assert!(notice.new);
    assert_eq!(notice.version, 1);
    let list = received(&a);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, notice.id);
    assert_eq!(list[0].title, "Rollout plan");
    assert_eq!(list[0].sender_account_id, kim_id.to_string());
    assert!(!list[0].from_own_account);
    let path = db_path(&a);
    let db = Database::open(&path).unwrap();
    let store = ReceivedStore::new(&db, root_beside(&path));
    assert_eq!(store.html(&notice.id, 1).unwrap(), "<h1>Rollout</h1>");

    // The payload (D81, D86): opened as Sean, it holds nothing that links
    // back to Kim's repository, workspace, chat, harness or document id.
    let upload = phoenix.relay.lock().mailbox_fake.posted[0].clone();
    let item = upload.header.item_id;
    assert!(acked(&phoenix, item));
    let delivery =
        ItemDelivery::parse(&upload.delivery_bytes(&id_of(&device_a())).unwrap()).unwrap();
    let kim_device = SenderDevice::new_for_testing(
        kim_id,
        id_of(&device_b()),
        device_b().public_identity().x25519_public,
    );
    let opened = delivery
        .open(
            &device_a(),
            &phoenix.relay.origin,
            &item,
            &kim_device,
            now_ms(),
        )
        .unwrap();
    assert_ne!(opened.body.share_id.to_string(), doc);
    let plain = String::from_utf8_lossy(&opened.body.to_bytes().unwrap()).into_owned();
    for linkage in [
        "fix-bug",
        "repo1",
        "w1",
        "r1",
        "claude_code",
        "m1",
        doc.as_str(),
    ] {
        assert!(!plain.contains(linkage), "payload carries {linkage}");
    }

    // A second version threads into the same received document.
    let db_b = Database::open(&db_path(&b)).unwrap();
    DocumentStore::new(&db_b, documents_root(&b))
        .replace(
            &doc,
            1,
            "<h1>Rollout v2</h1>",
            None,
            &WriteOrigin {
                source: WriteSource::Cli,
                author: DocumentAuthor::default(),
            },
        )
        .unwrap();
    share(&b, &doc, ShareTarget::Team { team_id: team }).await;
    let notice2 = next_received(&mut rx).await;
    assert_eq!(notice2.id, notice.id);
    assert_eq!(notice2.version, 2);
    assert!(!notice2.new);
    assert_eq!(received(&a).len(), 1);

    // The replay record follows retain_until: expires_at + 120 s.
    let until = upload.header.expires_at + 120_000;
    let origin = phoenix.relay.origin.as_str().to_string();
    assert!(records::seen(&db, &origin, &item, until).unwrap());
    assert!(!records::seen(&db, &origin, &item, until + 1).unwrap());
    // Served again, it is acknowledged without a fetch.
    let fetches = phoenix.relay.lock().mailbox_fake.fetches[&(item, id_of(&device_a()))];
    phoenix.relay.lock().mailbox_fake.inject(upload);
    drain(&a).await;
    assert_eq!(
        phoenix.relay.lock().mailbox_fake.fetches[&(item, id_of(&device_a()))],
        fetches
    );
    assert_eq!(
        phoenix
            .relay
            .lock()
            .mailbox_fake
            .acks
            .iter()
            .filter(|a| a.0 == item)
            .count(),
        2
    );
    assert_eq!(received(&a)[0].latest_version, 2);
    // The sweep drops the record once past it, never the document.
    records::sweep_expired(&db, until + 1).unwrap();
    assert!(!records::seen(&db, &origin, &item, 0).unwrap());
    assert_eq!(received(&a).len(), 1);
}

/// A share is the version's HTML only (D81, D96): the block resources a
/// local export inlines (workspace file excerpts and images, #1220) stay
/// on the sender's machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_carries_no_block_resources() {
    const EXCERPT: &str = "EXCERPT-ROW-9241";
    const RESOURCES_ELEMENT: &str = "data-claudette-block-resources";
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    let mut rx = a.client.received_documents();

    // Kim's workspace has a file that the document's table block reads, so
    // the version is stored with a resources sidecar.
    let files = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(files.path().join("data")).unwrap();
    std::fs::write(
        files.path().join("data/latency.csv"),
        format!("day,p50\n{EXCERPT},120\n"),
    )
    .unwrap();
    let db_b = Database::open(&db_path(&b)).unwrap();
    db_b.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    db_b.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
        .unwrap();
    db_b.update_workspace_status(
        "w1",
        &crate::model::WorkspaceStatus::Active,
        files.path().to_str(),
    )
    .unwrap();
    let html = r#"<html><body><cd-table data='{"columns":[{"key":"day"},{"key":"p50"}],"source":"data/latency.csv"}'></cd-table></body></html>"#;
    let doc = write_doc(&b, "Latency", html);
    let local = DocumentStore::new(&db_b, documents_root(&b))
        .export_html(&doc, None)
        .unwrap()
        .html;
    assert!(
        local.contains(RESOURCES_ELEMENT) && local.contains(EXCERPT),
        "the local export keeps the version's resources"
    );

    share(&b, &doc, ShareTarget::Team { team_id: team }).await;
    let notice = next_received(&mut rx).await;

    let upload = phoenix.relay.lock().mailbox_fake.posted[0].clone();
    let delivery =
        ItemDelivery::parse(&upload.delivery_bytes(&id_of(&device_a())).unwrap()).unwrap();
    let kim_device = SenderDevice::new_for_testing(
        kim_id,
        id_of(&device_b()),
        device_b().public_identity().x25519_public,
    );
    let opened = delivery
        .open(
            &device_a(),
            &phoenix.relay.origin,
            &upload.header.item_id,
            &kim_device,
            now_ms(),
        )
        .unwrap();
    assert_eq!(opened.body.html, html);
    let plain = String::from_utf8_lossy(&opened.body.to_bytes().unwrap()).into_owned();
    assert!(!plain.contains(RESOURCES_ELEMENT), "the resources element");
    assert!(!plain.contains(EXCERPT), "a workspace file excerpt");

    // What Sean stores is that HTML and nothing beside it.
    let path = db_path(&a);
    let db = Database::open(&path).unwrap();
    let store = ReceivedStore::new(&db, root_beside(&path));
    assert_eq!(store.html(&notice.id, 1).unwrap(), html);
}

/// D78: a person pinned on first use is not a recipient until the
/// fingerprint was compared.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_use_recipient_is_refused_until_compared() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, sean_id, b, kim_id, team) = platform(&phoenix).await;
    let doc = write_doc(&a, "Notes", "<p>notes</p>");

    let shared = share(&a, &doc, ShareTarget::Person { account_id: kim_id }).await;
    assert_eq!(shared.send_id, None);
    assert!(shared.sent_to.is_empty());
    assert_eq!(shared.missed.len(), 1);
    assert_eq!(shared.missed[0].account_id, kim_id);
    assert_eq!(shared.missed[0].reason, "not_verified");
    let shared = share(&a, &doc, ShareTarget::Team { team_id: team }).await;
    assert_eq!(shared.send_id, None);
    assert_eq!(shared.missed.len(), 1);
    assert_eq!(shared.missed[0].account_id, kim_id);
    assert_eq!(shared.missed[0].reason, "not_verified");
    assert_eq!(phoenix.relay.lock().mailbox_fake.post_calls, 0);

    let fp = a
        .client
        .pin(kim_id)
        .unwrap()
        .unwrap()
        .log()
        .account_fingerprint();
    a.client.inner.pins.trust_compared(kim_id, &fp).unwrap();
    let mut rx = b.client.received_documents();
    let shared = share(&a, &doc, ShareTarget::Person { account_id: kim_id }).await;
    assert!(shared.send_id.is_some());
    assert_eq!(shared.sent_to.len(), 1);
    assert_eq!(shared.sent_to[0].device_id, b64(&id_of(&device_b())));
    next_received(&mut rx).await;
    assert_eq!(received(&b).len(), 1);

    // Sharing with oneself as a person is a mistake, not an empty send.
    let err = a
        .client
        .share_document(
            &db_path(&a),
            &documents_root(&a),
            &doc,
            None,
            ShareTarget::Person {
                account_id: sean_id,
            },
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_target");
}

/// D82 and §21.9: items from an unpinned or refused sender are dropped
/// unopened and acknowledged; a forged, moved or misattributed item is
/// rejected. None of them is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_items_are_dropped_and_acknowledged() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let sean_device = id_of(&device_a());

    // The control: a genuine item from Kim's device is opened and stored,
    // after a look at her log.
    let genuine_kim = forge(&origin, &device_b(), kim_id);
    let log_gets = phoenix.relay.lock().log_get_calls;
    phoenix.relay.lock().mailbox_fake.inject(genuine_kim);
    drain(&a).await;
    assert_eq!(received(&a).len(), 1, "the control is stored");
    assert!(phoenix.relay.lock().log_get_calls > log_gets);

    // Unpinned: an account Sean never met. Its log is never fetched.
    let stranger = forge(&origin, &device_c(), Uuid::new_v4());
    let stranger_id = stranger.header.item_id;
    let log_gets = phoenix.relay.lock().log_get_calls;
    phoenix.relay.lock().mailbox_fake.inject(stranger);
    drain(&a).await;
    assert!(acked(&phoenix, stranger_id));
    assert_eq!(phoenix.relay.lock().log_get_calls, log_gets);
    assert_eq!(
        phoenix.relay.lock().mailbox_fake.fetches[&(stranger_id, sean_device)],
        1
    );

    // Claiming Kim's account from a device not in Kim's log.
    let mallory = forge(&origin, &device_mallory(), kim_id);
    let mallory_id = mallory.header.item_id;
    let delivery = ItemDelivery::parse(&mallory.delivery_bytes(&sean_device).unwrap()).unwrap();
    let kim_device = SenderDevice::new_for_testing(
        kim_id,
        id_of(&device_b()),
        device_b().public_identity().x25519_public,
    );
    assert!(matches!(
        delivery.open(&device_a(), &origin, &mallory_id, &kim_device, now_ms()),
        Err(OpenError::WrongSender)
    ));
    phoenix.relay.lock().mailbox_fake.inject(mallory);
    drain(&a).await;
    assert!(acked(&phoenix, mallory_id));

    // Moved: an item for another relay, and a genuine one under another id.
    let other = RelayOrigin::parse("https://other.example.com").unwrap();
    let elsewhere = forge(&other, &device_b(), kim_id);
    let elsewhere_id = elsewhere.header.item_id;
    phoenix.relay.lock().mailbox_fake.inject_raw(
        elsewhere_id,
        sean_device,
        elsewhere.delivery_bytes(&sean_device).unwrap(),
    );
    let genuine = forge(&origin, &device_b(), kim_id);
    let moved_id = Uuid::new_v4();
    phoenix.relay.lock().mailbox_fake.inject_raw(
        moved_id,
        sean_device,
        genuine.delivery_bytes(&sean_device).unwrap(),
    );
    drain(&a).await;
    assert!(acked(&phoenix, elsewhere_id));
    assert!(acked(&phoenix, moved_id));

    // Forged: the relay flips a ciphertext byte of Kim's real share.
    phoenix.relay.lock().mailbox_fake.corrupt_deliveries = true;
    let doc = write_doc(&b, "Tampered", "<p>t</p>");
    share(&b, &doc, ShareTarget::Team { team_id: team }).await;
    let forged_id = phoenix
        .relay
        .lock()
        .mailbox_fake
        .posted
        .last()
        .unwrap()
        .header
        .item_id;
    drain(&a).await;
    assert!(acked(&phoenix, forged_id));
    phoenix.relay.lock().mailbox_fake.corrupt_deliveries = false;
    assert_eq!(received(&a).len(), 1, "only the control");

    // Refused: Sean refuses Kim; an item from her genuine device is
    // dropped without a look at her log. Injected without a push, so
    // nothing runs before the counter is read.
    a.client.inner.pins.refuse(kim_id, "test").unwrap();
    let refused = forge(&origin, &device_b(), kim_id);
    let refused_id = refused.header.item_id;
    let log_gets = phoenix.relay.lock().log_get_calls;
    phoenix.relay.lock().mailbox_fake.inject(refused);
    drain(&a).await;
    assert!(acked(&phoenix, refused_id));
    assert_eq!(phoenix.relay.lock().log_get_calls, log_gets);
    assert_eq!(received(&a).len(), 1, "only the control");

    // Every dropped item is remembered, so a replay is not fetched again.
    let db = Database::open(&db_path(&a)).unwrap();
    for id in [
        stranger_id,
        mallory_id,
        elsewhere_id,
        moved_id,
        forged_id,
        refused_id,
    ] {
        assert!(
            records::seen(&db, origin.as_str(), &id, now_ms()).unwrap(),
            "replay record kept"
        );
    }
}

/// Append a `kind` device to the relay's copy of `account`'s log, signed
/// by device A.
pub(super) fn append_device(
    phoenix: &FakePhoenix,
    account: Uuid,
    subject: &DeviceIdentity,
    kind: DeviceKind,
    name: &str,
) {
    let mut st = phoenix.relay.lock();
    let log = &mut st.accounts.get_mut(&account).unwrap().1;
    let last = log.last().unwrap();
    let (seq, prev) = (last.seq + 1, last.hash());
    let entry = if kind == DeviceKind::Desktop {
        add_record(account, &device_a(), subject, seq, prev, name)
    } else {
        let p = subject.public_identity();
        DeviceRecord {
            account_id: account,
            seq,
            prev_hash: prev,
            created_at: now_ms(),
            signer: id_of(&device_a()),
            subject: p.ed25519_public,
            body: RecordBody::Add {
                x25519_pub: p.x25519_public,
                binding_sig: p.binding_signature,
                kind,
                name: name.into(),
            },
        }
        .sign(&device_a())
    };
    log.push(entry);
}

pub(super) fn device_d() -> DeviceIdentity {
    identity([0xd1; 32], [0xd2; 32])
}

/// D78: "my devices" means this account's other desktops, never this
/// device, a phone or a server. A device the relay will not address is
/// dropped and the rest resealed once (§21.6).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn own_desktops_exclude_this_device_and_phones() {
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
    append_device(
        &phoenix,
        sean_id,
        &device_d(),
        DeviceKind::Desktop,
        "Office",
    );
    append_device(
        &phoenix,
        sean_id,
        &device_mallory(),
        DeviceKind::Mobile,
        "Phone",
    );
    phoenix
        .relay
        .lock()
        .mailbox_fake
        .not_reachable
        .insert(id_of(&device_d()));

    let doc = write_doc(&a, "Mine", "<p>mine</p>");
    let shared = share(&a, &doc, ShareTarget::OwnDevices).await;
    let to: Vec<&str> = shared
        .sent_to
        .iter()
        .map(|r| r.device_id.as_str())
        .collect();
    assert_eq!(to, vec![b64(&id_of(&device_c())).as_str()]);
    assert!(shared.sent_to[0].own_account);
    assert_eq!(shared.sent_to[0].device_name, "Laptop");
    assert_eq!(shared.missed.len(), 1);
    assert_eq!(
        shared.missed[0].device_id.as_deref(),
        Some(b64(&id_of(&device_d())).as_str())
    );
    assert_eq!(shared.missed[0].reason, "not_reachable");

    let st = phoenix.relay.lock();
    assert_eq!(st.mailbox_fake.post_calls, 2, "one retry");
    assert_eq!(st.mailbox_fake.posted.len(), 1);
    let ids = &st.mailbox_fake.posted[0].header.recipient_device_ids;
    assert_eq!(ids, &vec![id_of(&device_c())]);
}

/// Items split by the relay's `mailbox_max_recipients`; the sent list
/// groups them back into one send; withdraw takes back what nobody
/// fetched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn split_list_and_withdraw() {
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    phoenix.relay.lock().discovery["limits"]["mailbox_max_recipients"] = json!(1);
    let (a, sean_id) = sean(&phoenix).await;
    append_device(
        &phoenix,
        sean_id,
        &device_c(),
        DeviceKind::Desktop,
        "Laptop",
    );
    append_device(
        &phoenix,
        sean_id,
        &device_d(),
        DeviceKind::Desktop,
        "Office",
    );

    let doc = write_doc(&a, "Split", "<p>split</p>");
    let shared = share(&a, &doc, ShareTarget::OwnDevices).await;
    assert_eq!(shared.sent_to.len(), 2);
    assert!(shared.missed.is_empty());
    {
        let st = phoenix.relay.lock();
        assert_eq!(st.mailbox_fake.posted.len(), 2);
        assert!(
            st.mailbox_fake
                .posted
                .iter()
                .all(|u| u.header.recipient_device_ids.len() == 1)
        );
    }

    let list = a.client.shares(&db_path(&a)).await.unwrap();
    assert!(list.available);
    assert!(list.synced, "both pages of the sent list were read");
    assert_eq!(list.sends.len(), 1);
    let send = &list.sends[0];
    assert_eq!(Some(&send.row.send_id), shared.send_id.as_ref());
    assert_eq!(send.row.document_id, doc);
    assert_eq!(send.row.recipients, 2);
    assert_eq!(send.row.state, "posted");
    assert_eq!(send.pending_devices, Some(2));

    let send_id = shared.send_id.unwrap();
    let w = a
        .client
        .withdraw_share(&db_path(&a), &send_id)
        .await
        .unwrap();
    assert_eq!(w.items_withdrawn, 2);
    assert_eq!(w.pending_deliveries, 2);
    assert_eq!(phoenix.relay.lock().mailbox_fake.withdrawn.len(), 2);
    let list = a.client.shares(&db_path(&a)).await.unwrap();
    assert_eq!(list.sends[0].row.state, "withdrawn");
    assert_eq!(
        list.sends[0].pending_devices,
        Some(0),
        "the relay holds none"
    );
    assert!(
        a.client
            .withdraw_share(&db_path(&a), "no-such-send")
            .await
            .is_err()
    );
}

pub(super) fn panicking_deps() -> DepsFactory {
    Arc::new(|| panic!("dependencies must not be built"))
}

fn received_root_exists(path: &Path) -> bool {
    root_beside(path).exists()
}

/// D52: with the relay off nothing of the mailbox runs, and received
/// documents (local data) stay readable. With it on, nothing is fetched
/// until the client connects.
#[tokio::test]
async fn the_relay_off_touches_no_mailbox_code() {
    for enabled in [None, Some("false")] {
        let dir = tempfile::tempdir().unwrap();
        let path = super::client::db_with(dir.path(), enabled, "https://relay.example.com");
        let control = RelayControl::new(
            path.clone(),
            "Mac".into(),
            panicking_deps(),
            Arc::new(Hooks::default()),
        )
        .unwrap();
        control.start_if_enrolled().await.unwrap();
        let err = control
            .doc_share("doc", None, ShareTarget::OwnDevices, None)
            .await
            .unwrap_err();
        assert_eq!(err.code, code::RELAY_DISABLED);
        assert_eq!(
            control.doc_withdraw("send").await.unwrap_err().code,
            code::RELAY_DISABLED
        );
        let shares = control.doc_shares().await.unwrap();
        assert!(!shares.available);
        assert!(shares.sends.is_empty());
        assert!(control.received_docs().unwrap().is_empty());
        assert!(!received_root_exists(&path), "nothing created at launch");
    }

    // Enabled and started, but not connected: no worker, no request.
    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let d = start_device_with(&phoenix, "offoffoffoffoffo", MemoryStore::new()).await;
    assert!(!d.client.mailbox().worker_running());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let st = phoenix.relay.lock();
    assert_eq!(st.mailbox_fake.pending_calls, 0);
    assert!(st.mailbox_fake.fetches.is_empty());
}

fn assert_send<T: Send>(_: &T) {}

/// The Tauri commands run these futures on a multi-threaded runtime, so
/// they must be `Send`: no `Database` may live across an await. CI never
/// builds the app crate, so pin it here.
#[tokio::test]
async fn the_share_futures_are_send() {
    let dir = tempfile::tempdir().unwrap();
    let path = super::client::db_with(dir.path(), None, "https://relay.example.com");
    let control = RelayControl::new(
        path,
        "Mac".into(),
        panicking_deps(),
        Arc::new(Hooks::default()),
    )
    .unwrap();
    assert_send(&control.doc_share("doc", None, ShareTarget::OwnDevices, None));
    assert_send(&control.doc_withdraw("send"));
    assert_send(&control.doc_shares());
}
