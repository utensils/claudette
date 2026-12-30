//! Teams a failed invite may have joined (#1374, #1473): leaving the team
//! an invite named out of a list does not save it from quarantine, creating a team
//! waits until none is pending, sharing treats a pending one like a
//! quarantined one, and an invite the rate limit left unchecked is checked
//! again.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use uuid::Uuid;

use super::client::Device;
use super::fake::FakePhoenix;
use super::teams::{
    add_member, contact, enable_teams, kim, platform, restart_kim, sean, wait_teams,
};
use super::teams_invites::{arrived, hold_reply};
use super::teams_leave::{garble_redeems, hide, known, link, lists, quarantined, sync};
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::teams::ContactStatus;

/// Sean's team "Platform" and Kim's pending invite to it.
async fn invited(phoenix: &FakePhoenix) -> (Device, Uuid, Device, Uuid, Uuid, Uuid) {
    enable_teams(phoenix);
    let (a, sean_id) = sean(phoenix).await;
    let (b, kim_id) = kim(phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_targeted_invite(team, kim_id, None);
    let invite = invite.await.unwrap().invite_id;
    wait_teams(&b, "the invite", |s| !s.invites.is_empty()).await;
    b.client.inner.teams.synced().await;
    (a, sean_id, b, kim_id, team, invite)
}

fn redeems(p: &FakePhoenix) -> usize {
    let st = p.relay.lock();
    (st.pushes.iter())
        .filter(|(_, e, _)| e == "team_invite_redeem")
        .count()
}

/// The relay garbles the reply to Kim's accept and leaves the team out of
/// the lists that follow, so nothing looks new. Listed later, even after a
/// restart, the team is still quarantined: the invite named it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_s_team_left_out_of_the_next_lists_is_quarantined() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, team, invite) = invited(&phoenix).await;
    garble_redeems(&phoenix);
    hide(&phoenix, team);
    b.client.accept_team_invite(invite).await.unwrap_err();
    sync(&b).await;

    let b = restart_kim(&phoenix, b).await;
    phoenix.relay.lock().teams_fake.tamper_list = None;
    if !phoenix.relay.lock().teams_fake.teams[&team]
        .members
        .contains(&kim_id)
    {
        add_member(&phoenix, team, kim_id);
    }
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team), "listed later");
    assert!(
        b.client.pin(sean_id).unwrap().is_none(),
        "pinned through it"
    );
    assert!(quarantined(&b, team));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A relay that refuses the redeem says nothing was joined. Kim may accept
/// on her other device later, and this one must not take her out again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_accept_does_not_quarantine_the_invite_s_team() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team, invite) = invited(&phoenix).await;
    phoenix.relay.lock().teams_fake.refuse_redeem = Some("team_full");
    let err = b.client.accept_team_invite(invite).await.unwrap_err();
    assert_eq!(err.remote_code(), Some(&ErrorCode::TeamFull));
    assert!(!quarantined(&b, team));
    b.client.inner.teams.synced().await;
    add_member(&phoenix, team, kim_id);
    sync(&b).await;
    assert!(lists(&b.client.teams_snapshot(), team));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay shows Kim an invite as one into another team than its signed
/// record is for: the reply is refused, and the team it joined is
/// quarantined like the one it showed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accept_that_joins_another_team_than_shown_is_refused() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team, invite) = invited(&phoenix).await;
    let shown = Uuid::new_v4();
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        for i in r["invites"].as_array_mut().unwrap() {
            i["team_id"] = json!(shown.to_string());
        }
    }));
    sync(&b).await;
    let err = b.client.accept_team_invite(invite).await.unwrap_err();
    let other_team = RelayError::Mismatch("team invite team is not the one shown");
    assert_eq!(err, other_team);
    assert!(quarantined(&b, team) && quarantined(&b, shown));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// An invite the relay does not list names no team to quarantine if it
/// fails, so it is not redeemed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invite_the_relay_does_not_list_is_not_redeemed() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, _team, invite) = invited(&phoenix).await;
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(|r| r["invites"] = json!([])));
    sync(&b).await;
    let err = b.client.accept_team_invite(invite).await.unwrap_err();
    assert_eq!(err, RelayError::TeamInviteNotOpen);
    assert_eq!(redeems(&phoenix), 0);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// While a failed redeem waits for a sync to quarantine what it joined, a
/// new team would look like that one: creating one is refused, unsent. Once
/// a sync settled it, Kim's new team is hers to keep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_team_is_created_while_a_quarantine_is_pending() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, _team, invite) = invited(&phoenix).await;
    garble_redeems(&phoenix);
    let reply = hold_reply(&phoenix, "team_invite_redeem");
    let (accepted, ()) = tokio::join!(b.client.accept_team_invite(invite), async {
        arrived(&reply).await;
        let err = b.client.create_team("Mine").await.unwrap_err();
        assert_eq!(err, RelayError::TeamCheckPending, "while it is checked");
        phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(|r| r["teams"] = json!("?")));
        reply.release.notify_one();
    });
    accepted.unwrap_err();
    let err = b.client.create_team("Mine").await.unwrap_err();
    assert_eq!(err, RelayError::TeamCheckPending);
    let teams = phoenix.relay.lock().teams_fake.teams.len();
    assert_eq!(teams, 1, "sent anyway");

    phoenix.relay.lock().teams_fake.tamper_list = None;
    sync(&b).await;
    let mine = b.client.create_team("Mine").await.unwrap();
    sync(&b).await;
    assert!(lists(&b.client.teams_snapshot(), mine));
    assert!(!quarantined(&b, mine));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The other order: a team is being created when an invite is redeemed. The
/// redeem waits, so its baseline has the new team and its failure does not
/// quarantine it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redeem_waits_for_a_team_being_created() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, _sean_id) = sean(&phoenix).await;
    let (b, _kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = link(&a, team).await;
    b.client.inner.teams.synced().await;
    // The relay has the new team only from its reply on, or from when it
    // applies a redeem that did not wait for that.
    let created = Arc::new(AtomicBool::new(false));
    {
        let mut st = phoenix.relay.lock();
        let (list, redeem) = (Arc::clone(&created), Arc::clone(&created));
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            if !list.load(Ordering::SeqCst) {
                r["teams"] = json!([]);
            }
        }));
        st.teams_fake.tamper_redeem = Some(Box::new(move |r| {
            redeem.store(true, Ordering::SeqCst);
            r["team_id"] = json!("not-a-uuid");
        }));
    }
    let reply = hold_reply(&phoenix, "team_create");
    let (mine, redeemed, ()) = tokio::join!(
        b.client.create_team("Mine"),
        async {
            arrived(&reply).await;
            b.client.redeem_invite_link(&invite).await
        },
        async {
            // Long enough for a redeem that does not wait to finish.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            created.store(true, Ordering::SeqCst);
            reply.release.notify_one();
        }
    );
    redeemed.unwrap_err();
    let mine = mine.unwrap();
    assert!(quarantined(&b, team));
    assert!(!quarantined(&b, mine), "the user's new team");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay limits log reads when Kim accepts, and again at the sync that
/// follows. Sean is not refused for it: he shows as not checked yet, and is
/// checked again after the relay's `retry_after`, with nothing else asking.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limited_teammate_is_unavailable_and_checked_again() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, _kim_id, _team, invite) = invited(&phoenix).await;
    {
        let mut st = phoenix.relay.lock();
        st.log_get_error = Some("rate_limited");
        st.retry_after = Some(2);
    }
    b.client.accept_team_invite(invite).await.unwrap_err();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    let status = &contact(&s, sean_id).unwrap().status;
    assert!(
        matches!(status, ContactStatus::Unavailable { .. }),
        "{status:?}"
    );
    phoenix.relay.lock().log_get_error = None;
    wait_teams(&b, "Sean checked again", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Leave every team of `d` but those in `before` pending quarantine, for as
/// long as the returned hold lives: no sync settles it meanwhile.
fn leave_pending(d: &Device, before: HashSet<Uuid>) -> impl Drop + use<> {
    let hold = d.client.inner.teams.begin_redeem();
    d.client.inner.teams.quarantine_new_since(before);
    hold
}

/// Sharing treats a team pending quarantine like a quarantined one: not a
/// target, and someone known only through it is left out.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_is_shared_through_a_team_pending_quarantine() {
    use super::share::{db_path, documents_root, enable_mailbox, share, write_doc};
    use crate::relay::share::{ShareError, ShareTarget};

    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, sean_id, b, _kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    let doc = write_doc(&b, "Plan", "<p>plan</p>");
    let _hold = leave_pending(&b, HashSet::new());
    assert!(!quarantined(&b, team), "only pending");

    let to_team = ShareTarget::Team { team_id: team };
    let (db, root) = (db_path(&b), documents_root(&b));
    let refused = b
        .client
        .share_document(&db, &root, &doc, None, to_team, None);
    let refused = refused.await.unwrap_err();
    assert!(
        matches!(refused, ShareError::InvalidTarget(_)),
        "{refused:?}"
    );
    let to_sean = ShareTarget::Person {
        account_id: sean_id,
    };
    let shared = share(&b, &doc, to_sean).await;
    assert!(shared.sent_to.is_empty());
    assert_eq!(shared.missed[0].reason, "quarantined");
    assert!(phoenix.relay.lock().mailbox_fake.posted.is_empty());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Sean's team, pending quarantine for as long as the returned hold lives,
/// and the item Kim, whom he knows only through it, sent him meanwhile. It
/// is held: not opened, not stored, and not acknowledged, so not lost
/// (#1473). `pinned` is whether Sean has pinned her.
#[cfg(not(windows))]
async fn held_from_a_pending_team(
    phoenix: &FakePhoenix,
    pinned: bool,
) -> (Device, Device, Uuid, Uuid, impl Drop + use<>) {
    use super::share::{acked, drain, enable_mailbox, received, share, write_doc};
    use crate::relay::share::ShareTarget;

    enable_mailbox(phoenix);
    let (a, _sean_id, b, kim_id, team) = platform(phoenix).await;
    a.client.inner.teams.synced().await;
    let hold = leave_pending(&a, HashSet::new());
    assert!(!quarantined(&a, team), "only pending");
    if !pinned {
        a.client.inner.pins.forget(kim_id).unwrap();
    }
    let doc = write_doc(&b, "Plan", "<p>plan</p>");
    share(&b, &doc, ShareTarget::Team { team_id: team }).await;
    drain(&a).await;
    assert!(received(&a).is_empty(), "opened and stored");
    let item = phoenix.relay.lock().mailbox_fake.posted[0].header.item_id;
    assert!(!acked(phoenix, item), "acknowledged, so lost");
    (a, b, team, item, hold)
}

/// Receiving does too, but an item can only be dropped once: it is held
/// until a sync settles the team. That one quarantines it, and lists the
/// mailbox again by itself: only now is the item dropped.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_from_a_pending_team_is_dropped_once_it_is_quarantined() {
    use super::share::{acked, drain, received};

    let phoenix = FakePhoenix::start().await;
    let (a, b, team, item, hold) = held_from_a_pending_team(&phoenix, true).await;
    // Hiding the team from a listing does not get the item opened.
    hide(&phoenix, team);
    drain(&a).await;
    assert!(received(&a).is_empty() && !acked(&phoenix, item), "hidden");
    phoenix.relay.lock().teams_fake.tamper_list = None;
    drop(hold);
    a.client.inner.teams.synced().await;
    a.client.mailbox().fetched().await;
    assert!(quarantined(&a, team));
    assert!(received(&a).is_empty(), "opened and stored");
    assert!(acked(&phoenix, item), "dropped, so acknowledged");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The team turns out to be one of Sean's (a redeem of it passed its
/// checks): the item is delivered, with nothing else asking for it, also
/// when Kim is pinned only by the sync that settled it.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_from_a_pending_team_that_is_fine_is_delivered() {
    use super::share::{acked, received};

    for pinned in [true, false] {
        let phoenix = FakePhoenix::start().await;
        let (a, b, team, item, hold) = held_from_a_pending_team(&phoenix, pinned).await;
        let inner = &a.client.inner;
        inner.teams.joined_by_redeem(&inner.pins, team);
        drop(hold);
        inner.teams.synced().await;
        a.client.mailbox().fetched().await;
        assert_eq!(received(&a).len(), 1, "pinned before: {pinned}");
        assert!(acked(&phoenix, item));
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}

/// #1473: Kim pastes a link whose redeem will fail, and accepts an invite
/// into another team meanwhile. The accept waits, so the failure cannot
/// mistake its team for what the link joined. The same the other way round.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_redeem_does_not_quarantine_what_another_one_joined() {
    for link_fails in [true, false] {
        let phoenix = FakePhoenix::start().await;
        let (a, _sean_id, b, kim_id, invited, invite) = invited(&phoenix).await;
        let linked = a.client.create_team("Linked").await.unwrap();
        let pasted = link(&a, linked).await;
        let (bad, good) = match link_fails {
            true => (linked, invited),
            false => (invited, linked),
        };
        phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
            if r["team_id"] == json!(bad.to_string()) {
                r["team_id"] = json!("not-a-uuid");
            }
        }));
        let reply = hold_reply(&phoenix, "team_invite_redeem");
        let (accept, redeem) = (
            async || b.client.accept_team_invite(invite).await,
            async || b.client.redeem_invite_link(&pasted).await,
        );
        // Long enough for a redeem that does not wait to finish.
        let release = async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            reply.release.notify_one();
        };
        let (failed, passed) = if link_fails {
            let second = async {
                arrived(&reply).await;
                tokio::join!(accept(), release).0
            };
            tokio::join!(redeem(), second)
        } else {
            let second = async {
                arrived(&reply).await;
                tokio::join!(redeem(), release).0
            };
            tokio::join!(accept(), second)
        };
        failed.unwrap_err();
        assert_eq!(passed.unwrap().team_id, good);
        assert!(quarantined(&b, bad), "link fails: {link_fails}");
        assert!(!quarantined(&b, good), "link fails: {link_fails}");
        let members = phoenix.relay.lock().teams_fake.teams[&good].members.clone();
        assert!(members.contains(&kim_id), "and it was left");
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}

/// #1473: a team whose invite passed its checks is known at once, before
/// any sync listed it. The relay hides it from every list until the next
/// redeem fails: it is not what that one joined.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_verified_team_is_known_before_a_sync_lists_it() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team, invite) = invited(&phoenix).await;
    let other = a.client.create_team("Other").await.unwrap();
    let pasted = link(&a, other).await;
    hide(&phoenix, team);
    b.client.accept_team_invite(invite).await.unwrap();
    assert!(known(&b, team));
    b.client.inner.teams.synced().await;

    let failing = Arc::new(AtomicBool::new(false));
    {
        let mut st = phoenix.relay.lock();
        let (list, redeem) = (Arc::clone(&failing), Arc::clone(&failing));
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            if !list.load(Ordering::SeqCst) {
                r["teams"] = json!([]);
            }
        }));
        st.teams_fake.tamper_redeem = Some(Box::new(move |r| {
            redeem.store(true, Ordering::SeqCst);
            r["team_id"] = json!("not-a-uuid");
        }));
    }
    b.client.redeem_invite_link(&pasted).await.unwrap_err();
    assert!(quarantined(&b, other));
    assert!(!quarantined(&b, team), "a team whose invite was verified");
    a.client.shutdown().await;
    b.client.shutdown().await;
}
