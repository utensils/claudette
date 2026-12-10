//! Relay phase 3 end to end (#1282): sharing a document through the
//! mailbox, between two accounts through a team.

use super::*;

/// Kim joins Sean's team through a link (so she pins Sean by the link's
/// fingerprint), shares a document with the team, and Sean's desktop
/// receives it through the real relay, stored apart from his own
/// documents.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_document_shared_with_a_team_reaches_the_teammate() {
    use claudette::documents::received::{ReceivedStore, root_beside};
    use claudette::documents::store::DocumentStore;
    use claudette::model::{DocumentAuthor, NewDocument, WriteOrigin, WriteSource};
    use claudette::relay::share::ShareTarget;
    use claudette::relay::teams::InviteLink;

    let env = env();
    let sean_device = Device::new("sean", &env.origin);
    let sean = sign_in_root(&env, &sean_device, "E2E Sean").await;
    let features = &sean.discovery().expect("discovery").features;
    if !features.mailbox || !features.teams {
        // With this checkout's relay, mailbox and teams on, the script sets
        // RELAY_E2E_EXPECT_MAILBOX=1: a relay without them is a failure.
        assert!(
            std::env::var("RELAY_E2E_EXPECT_MAILBOX").as_deref() != Ok("1"),
            "RELAY_E2E_EXPECT_MAILBOX=1 but the relay does not offer the mailbox and teams"
        );
        eprintln!("the mailbox or teams are off at this relay: skipped");
        sean.shutdown().await;
        return;
    }
    let kim_device = Device::new("kim", &env.origin);
    let kim = sign_in_root(&env, &kim_device, "E2E Kim").await;
    let sean_id = sean.own_account().unwrap();

    let team = sean.create_team("E2E Mailbox").await.unwrap();
    let invite = sean
        .create_link_invite(team, Some(Role::Viewer))
        .await
        .unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    assert!(
        kim.redeem_invite_link(&link)
            .await
            .unwrap()
            .inviter_verified
    );
    // Sean pins Kim through the team (first use, §6.7). Until then an item
    // from her is dropped unopened (D82).
    let kim_id = kim.own_account().unwrap();
    let deadline = Instant::now() + WAIT;
    while sean.pin(kim_id).unwrap().is_none() {
        assert!(Instant::now() < deadline, "Sean never pinned Kim");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let kim_docs = kim_device.dir.path().join("documents");
    let doc = {
        let db = Database::open(&kim_device.db_path()).unwrap();
        DocumentStore::new(&db, kim_docs.clone())
            .create(
                &NewDocument {
                    title: Some("E2E plan".into()),
                    html: "<h1>Shared through the relay</h1>".into(),
                    ..Default::default()
                },
                &WriteOrigin {
                    source: WriteSource::Cli,
                    author: DocumentAuthor::default(),
                },
            )
            .unwrap()
            .document
            .id
    };

    let mut received = sean.received_documents();
    let t = Instant::now();
    let shared = kim
        .share_document(
            &kim_device.db_path(),
            &kim_docs,
            &doc,
            None,
            ShareTarget::Team { team_id: team },
            None,
        )
        .await
        .expect("share");
    assert!(shared.send_id.is_some(), "{shared:?}");
    assert!(shared.missed.is_empty(), "{:?}", shared.missed);
    assert_eq!(shared.sent_to.len(), 1);
    assert_eq!(shared.sent_to[0].account_id, sean_id);

    let notice = tokio::time::timeout(WAIT, received.recv())
        .await
        .expect("Sean receives the document")
        .unwrap();
    println!("[relay-e2e] mailbox share delivered: {:?}", t.elapsed());
    assert!(notice.new);
    let sean_db = sean_device.db_path();
    let db = Database::open(&sean_db).unwrap();
    let store = ReceivedStore::new(&db, root_beside(&sean_db));
    let list = store.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "E2E plan");
    assert_eq!(list[0].sender_account_id, kim_id.to_string());
    assert_eq!(
        store.html(&notice.id, 1).unwrap(),
        "<h1>Shared through the relay</h1>"
    );

    // Kim's sent list: the relay was acknowledged, nothing is pending.
    let sends = kim.shares(&kim_device.db_path()).await.unwrap();
    assert!(sends.synced);
    assert_eq!(sends.sends.len(), 1);
    let deadline = Instant::now() + WAIT;
    loop {
        let s = kim.shares(&kim_device.db_path()).await.unwrap();
        if s.sends[0].pending_devices == Some(0) {
            break;
        }
        assert!(Instant::now() < deadline, "the item was never acknowledged");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }

    kim.shutdown().await;
    sean.shutdown().await;
}
