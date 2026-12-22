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

// ---- Phase 3 end to end on a local relay (#1285) ----
//
// The recipient desktop goes offline before each send and comes back
// after, so every case is decided by its own listing, not by a race with a
// push. "Nothing arrived" is never inferred from silence: the relay lists
// pending items oldest first (§21.6), so each test sends a later sentinel
// from an untampered sender and waits for it; once it is stored, the
// listing has already handled every earlier item.

use claudette::relay::share::{ShareTarget as Target, Shared};
use phase3::{
    another_desktop, deliveries, dropped_steps_since, join, mailbox_and_teams,
    newest_item_recipients, next_received, offered, received, record_items, replace_newest_wrap,
    restore_log, rewrite_newest_body, rewrite_newest_header, rewrite_root, save_log, share_new,
    start_receiving, team_with_link, wait_pinned, watch_drops,
};

/// Case 2 and case 7: a share to this account's own desktops reaches the
/// other active desktop and not a revoked one. The relay's stored header
/// names one recipient, so the revoked desktop was never addressed (not
/// merely refused by the relay).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn a_share_to_own_desktops_reaches_them_and_skips_a_revoked_one() {
    let env = env();
    let a_device = Device::new("own-a", &env.origin);
    let a = sign_in_root(&env, &a_device, "E2E Own").await;
    if !offered(
        a.mailbox_config().is_some(),
        "RELAY_E2E_EXPECT_MAILBOX",
        "the mailbox",
    ) {
        a.shutdown().await;
        return;
    }
    let account = a.own_account().unwrap();
    let b_device = Device::new("own-b", &env.origin);
    let b = another_desktop(&a, &b_device).await;
    let c_device = Device::new("own-c", &env.origin);
    let c = another_desktop(&a, &c_device).await;
    let b_id = b.device_id();
    let c_id = c.device_id();
    // B goes offline, so the item waits on the relay for it.
    b.shutdown().await;
    c.shutdown().await;
    a.revoke_device(device_id_bytes(&c_id), RevokeReason::Lost)
        .await
        .expect("C revoked");

    let shared = share_new(
        &a,
        &a_device,
        "E2E own",
        "<p>to my desktops</p>",
        Target::OwnDevices,
        None,
    )
    .await;
    record_items(&env, account).await;
    assert!(shared.missed.is_empty(), "{:?}", shared.missed);
    let to: Vec<&str> = shared
        .sent_to
        .iter()
        .map(|r| r.device_id.as_str())
        .collect();
    assert_eq!(to, [b_id.as_str()], "only the other active desktop");
    assert!(shared.sent_to.iter().all(|r| r.own_account));
    assert!(!to.contains(&c_id.as_str()), "the revoked desktop");
    assert_eq!(
        newest_item_recipients(&env, account).await,
        1,
        "the signed header names one recipient"
    );

    let (b, mut rx) = start_receiving(&b_device).await;
    assert_eq!(
        next_received(&b_device, &mut rx, "B receives the share").await,
        "E2E own"
    );
    let list = received(&b_device);
    assert_eq!(list.len(), 1);
    assert!(list[0].from_own_account);
    assert_eq!(list[0].sender_trust, "own");
    println!("[relay-e2e] own-desktop share delivered; the revoked desktop was not addressed");

    b.shutdown().await;
    a.shutdown().await;
}

/// Sean's receiving desktop A (offline during the sends), his sending
/// desktop S, and Kim, in Sean's team. With `sean_pins_kim`, A pins Kim
/// before it goes offline; without it, A is offline before she joins.
/// Kim's team shares reach S too; the tests only look at A's deliveries.
struct Fixture {
    a_device: Device,
    /// A's device id.
    a_id: String,
    /// A's pin of Kim when it went offline, if it pinned her.
    a_pin_of_kim: Option<claudette::relay::device_log::Pin>,
    s_device: Device,
    /// `None` once stopped.
    s: Option<RelayClient>,
    kim_device: Device,
    kim: RelayClient,
    team: Uuid,
    kim_id: Uuid,
}

impl Fixture {
    /// `None`: the relay does not offer the mailbox and teams (skipped).
    async fn new(env: &Env, name: &str, sean_pins_kim: bool) -> Option<Self> {
        let a_device = Device::new("recv-a", &env.origin);
        let a = sign_in_root(env, &a_device, &format!("E2E {name} Sean")).await;
        if !mailbox_and_teams(&a) {
            a.shutdown().await;
            return None;
        }
        let s_device = Device::new("send-s", &env.origin);
        let s = Some(another_desktop(&a, &s_device).await);
        let (team, link) = team_with_link(&a, &format!("E2E {name}")).await;
        let kim_device = Device::new("kim", &env.origin);
        let kim = sign_in_root(env, &kim_device, &format!("E2E {name} Kim")).await;
        let kim_id = kim.own_account().unwrap();
        let a_id = a.device_id();
        let a_pin_of_kim = if sean_pins_kim {
            join(&kim, &link).await;
            wait_pinned(&a, kim_id).await;
            let pin = a.pin(kim_id).unwrap();
            a.shutdown().await;
            pin
        } else {
            // A never sees Kim as a teammate: it is offline from before
            // she joins.
            a.shutdown().await;
            join(&kim, &link).await;
            None
        };
        Some(Self {
            a_device,
            a_id,
            a_pin_of_kim,
            s_device,
            s,
            kim_device,
            kim,
            team,
            kim_id,
        })
    }

    fn s(&self) -> &RelayClient {
        self.s.as_ref().expect("S is running")
    }

    fn sean(&self) -> Uuid {
        self.s().own_account().unwrap()
    }

    /// Stop S, so Kim's items to it stay pending too.
    async fn stop_s(&mut self) {
        if let Some(s) = self.s.take() {
            s.shutdown().await;
        }
    }

    async fn kim_shares(&self, title: &str, html: &str, expires: Option<u64>) -> Shared {
        let shared = share_new(
            &self.kim,
            &self.kim_device,
            title,
            html,
            Target::Team { team_id: self.team },
            expires,
        )
        .await;
        assert!(shared.missed.is_empty(), "{:?}", shared.missed);
        // A was addressed, so "A never got it" cannot mean "A was never
        // sent it".
        assert!(
            shared.sent_to.iter().any(|r| r.device_id == self.a_id),
            "the share was not sent to A"
        );
        record_items(&env(), self.kim_id).await;
        shared
    }

    /// S sends the sentinel to A (its own account's other desktop).
    async fn sentinel(&self) {
        let shared = share_new(
            self.s(),
            &self.s_device,
            "E2E sentinel",
            "<p>sentinel</p>",
            Target::OwnDevices,
            None,
        )
        .await;
        assert_eq!(shared.sent_to.len(), 1, "the sentinel goes to A only");
        assert_eq!(shared.sent_to[0].device_id, self.a_id);
        record_items(&env(), self.sean()).await;
    }

    async fn stop(mut self) {
        self.stop_s().await;
        self.kim.shutdown().await;
        drop((self.a_device, self.s_device, self.kim_device));
    }
}

/// Case 3 (D93): the relay substitutes the sender's key by rewriting her
/// account's log in its database (a compromised relay, the same method as
/// `a_root_rewritten_in_the_relay_database_is_an_identity_change`). The
/// recipient marks Kim `IdentityChanged` and holds her item: it is not
/// fetched (the relay counts no fetch), opened, stored or acknowledged.
/// When the relay serves the real log again, the held item opens, which
/// shows it was held and not dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn an_item_from_a_sender_whose_key_the_relay_substituted_is_held() {
    use claudette::relay::teams::ContactStatus;
    let env = env();
    let Some(f) = Fixture::new(&env, "Held", true).await else {
        return;
    };
    let pinned = f.a_pin_of_kim.as_ref().expect("A pinned Kim").head();

    let shared = f.kim_shares("E2E held", "<p>held</p>", None).await;
    assert_eq!(shared.sent_to.len(), 2, "A and S");
    save_log(&env, f.kim_id).await;
    rewrite_root(&env, f.kim_id, pinned.0).await;
    f.sentinel().await;

    let (a, mut rx) = start_receiving(&f.a_device).await;
    assert_eq!(
        next_received(&f.a_device, &mut rx, "the sentinel").await,
        "E2E sentinel"
    );
    let mut teams = a.teams();
    a.refresh_teams();
    wait_watch(&mut teams, "Kim shown as IdentityChanged", |t| {
        t.contacts.iter().any(|c| {
            c.account_id == f.kim_id && matches!(c.status, ContactStatus::IdentityChanged { .. })
        })
    })
    .await;
    assert_eq!(
        deliveries(&env, f.kim_id, &f.a_id).await,
        (1, 0),
        "Kim's item stays on the relay, never fetched"
    );
    assert_eq!(received(&f.a_device).len(), 1, "only the sentinel");
    assert_eq!(a.pin(f.kim_id).unwrap().unwrap().head(), pinned);
    println!("[relay-e2e] substituted sender key: item held, contact IdentityChanged");

    // The relay serves Kim's real log again: the held item opens.
    restore_log(&env, f.kim_id).await;
    a.mailbox().request_fetch();
    assert_eq!(
        next_received(&f.a_device, &mut rx, "the held item").await,
        "E2E held"
    );
    assert_eq!(
        deliveries(&env, f.kim_id, &f.a_id).await.0,
        0,
        "acknowledged"
    );
    println!("[relay-e2e] the held item opened once the real log was served");

    a.shutdown().await;
    f.stop().await;
}

/// Case 4: items the relay rewrote or forged are rejected and never
/// stored. A compromised relay can change only what it stores, so the test
/// changes it there: one byte of a body in its mailbox storage directory,
/// one byte of a signed header in its database, and one recipient's key
/// wrap (replaced by zeros). Each is dropped and acknowledged, at the step
/// of §21.9 the client logs for it: the body at step 5 (its hash), the
/// header at step 3 (its signature), the wrap at step 6. Without the hash
/// check the body would fail at step 7, and without the signature check
/// the header at step 6, so the steps show those two checks ran. A later
/// untampered item from the same sender opens.
///
/// Step 6 for the wrap does not show the low-order ephemeral check (§4.1)
/// ran: the relay cannot forge a wrap that opens, so a zeroed wrap fails
/// step 6 with or without it. The unit tests pin that check
/// (`negative_zero_ephemeral_wrap_is_rejected` in
/// `src/relay/mailbox/tests/vectors.rs`, `weak_keys_are_rejected` in
/// `tests/rejections.rs`) and the other checks of §21.9.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn items_the_relay_rewrote_or_forged_are_rejected() {
    let env = env();
    let Some(mut f) = Fixture::new(&env, "Forged", true).await else {
        return;
    };
    // S is a recipient too and would race the rewrites, dropping some of
    // these items itself. Stopped, A is the only client that drops any.
    f.stop_s().await;
    f.kim_shares("E2E body", "<p>body</p>", None).await;
    rewrite_newest_body(&env, f.kim_id).await;
    f.kim_shares("E2E header", "<p>header</p>", None).await;
    rewrite_newest_header(&env, f.kim_id).await;
    f.kim_shares("E2E wrap", "<p>wrap</p>", None).await;
    replace_newest_wrap(&env, f.kim_id, &f.a_id).await;
    f.kim_shares("E2E intact", "<p>intact</p>", None).await;

    let mark = watch_drops();
    let (a, mut rx) = start_receiving(&f.a_device).await;
    assert_eq!(
        next_received(&f.a_device, &mut rx, "the untampered item").await,
        "E2E intact"
    );
    // The relay lists oldest first: the body, the header, then the wrap.
    assert_eq!(
        dropped_steps_since(mark),
        [5, 3, 6],
        "the §21.9 step each tampered item was dropped at (body, header, wrap)"
    );
    let titles: Vec<String> = received(&f.a_device).into_iter().map(|d| d.title).collect();
    assert_eq!(titles, ["E2E intact"], "no tampered item was stored");
    assert_eq!(
        deliveries(&env, f.kim_id, &f.a_id).await.0,
        0,
        "every tampered item was dropped and acknowledged"
    );
    println!(
        "[relay-e2e] rewritten body, forged header and swapped wrap dropped at steps 5, 3 and 6"
    );

    a.shutdown().await;
    f.stop().await;
}

/// Case 5 and case 6: an item that expires, and one its sender withdraws,
/// before the recipient fetches them never arrive. The relay no longer
/// lists either; a later item does arrive.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn expired_and_withdrawn_items_never_reach_the_recipient() {
    let env = env();
    let Some(mut f) = Fixture::new(&env, "Gone", true).await else {
        return;
    };
    // Neither of Sean's desktops fetches before the withdraw.
    f.stop_s().await;
    f.kim_shares("E2E expired", "<p>expires</p>", Some(2)).await;
    let t = Instant::now();
    let withdrawn = f
        .kim_shares("E2E withdrawn", "<p>withdrawn</p>", None)
        .await;
    let w = f
        .kim
        .withdraw_share(&f.kim_device.db_path(), withdrawn.send_id.as_ref().unwrap())
        .await
        .expect("withdraw");
    assert_eq!(w.items_withdrawn, 1);
    assert_eq!(w.pending_deliveries, 2, "A and S had not fetched it");
    // Past the expiry (2 s after the item's `created_at`, which is before
    // `t`), with a margin.
    let expiry = Duration::from_millis(2500);
    if let Some(rest) = expiry.checked_sub(t.elapsed()) {
        tokio::time::sleep(rest).await;
    }
    f.kim_shares("E2E later", "<p>later</p>", None).await;

    let (a, mut rx) = start_receiving(&f.a_device).await;
    assert_eq!(
        next_received(&f.a_device, &mut rx, "the later item").await,
        "E2E later"
    );
    let titles: Vec<String> = received(&f.a_device).into_iter().map(|d| d.title).collect();
    assert_eq!(
        titles,
        ["E2E later"],
        "neither the expired nor the withdrawn item"
    );
    let sends = f.kim.shares(&f.kim_device.db_path()).await.unwrap();
    assert!(sends.synced);
    println!("[relay-e2e] expired and withdrawn items were not delivered");

    a.shutdown().await;
    f.stop().await;
}

/// Case 8 (D82): an item from a sender the recipient never pinned is
/// dropped unopened and acknowledged. Kim joins Sean's team while A is
/// offline, shares, and leaves the team before A comes back, so A never
/// meets her as a teammate and never pins her on first use.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs a running relay: make relay-e2e"]
async fn an_item_from_an_unpinned_sender_is_dropped() {
    let env = env();
    let Some(f) = Fixture::new(&env, "Unpinned", false).await else {
        return;
    };
    let shared = f.kim_shares("E2E unpinned", "<p>unpinned</p>", None).await;
    assert_eq!(shared.sent_to.len(), 2, "A and S");
    f.kim.leave_team(f.team).await.expect("Kim leaves");
    f.sentinel().await;

    let (a, mut rx) = start_receiving(&f.a_device).await;
    assert_eq!(
        next_received(&f.a_device, &mut rx, "the sentinel").await,
        "E2E sentinel"
    );
    assert!(a.pin(f.kim_id).unwrap().is_none(), "A never pinned Kim");
    let titles: Vec<String> = received(&f.a_device).into_iter().map(|d| d.title).collect();
    assert_eq!(titles, ["E2E sentinel"], "Kim's item was not stored");
    assert_eq!(
        deliveries(&env, f.kim_id, &f.a_id).await.0,
        0,
        "Kim's item was dropped and acknowledged"
    );
    println!("[relay-e2e] an unpinned sender's item was dropped");

    a.shutdown().await;
    f.stop().await;
}
