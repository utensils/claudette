//! Teams a failed invite may have joined (#1374, #1473): leaving the team
//! an invite named out of a list does not save it from quarantine, creating a team
//! waits until none is pending, sharing treats a pending one like a
//! quarantined one, and an invite the rate limit left unchecked is checked
//! again. Also what waits meanwhile: the next invite, and items from people
//! who are not pinned yet.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::json;
use uuid::Uuid;

use super::client::Device;
#[cfg(not(windows))]
use super::client::wait_until;
use super::fake::FakePhoenix;
use super::teams::{
    add_member, confirm, contact, enable_teams, joined_elsewhere, kim, know, platform, restart_kim,
    sean, wait_teams,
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

/// How often the relay was asked for `event` on `topic`.
pub(super) fn frames(p: &FakePhoenix, topic: &str, event: &str) -> usize {
    let st = p.relay.lock();
    let is = |f: &&serde_json::Value| f[2] == json!(topic) && f[3] == json!(event);
    st.frames.iter().filter(is).count()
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
    confirm(&b, team).await;
    b.client.inner.teams.synced().await;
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
    for (link_fails, link_first) in [(true, true), (false, false), (true, false), (false, true)] {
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
        let (linked, accepted) = if link_first {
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
            let (accepted, linked) = tokio::join!(accept(), second);
            (linked, accepted)
        };
        let (failed, passed) = match link_fails {
            true => (linked, accepted),
            false => (accepted, linked),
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

/// A failed redeem lets go of the lock before it leaves
/// what appeared, so a relay that answers no leave holds up the next accept
/// by one of them at most.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn leaving_many_teams_does_not_hold_up_the_next_accept() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, _sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let bad = a.client.create_team("Bad").await.unwrap();
    let extra = a.client.create_team("Extra").await.unwrap();
    let good = a.client.create_team("Good").await.unwrap();
    let pasted = link(&a, bad).await;
    let invite = a.client.create_targeted_invite(good, kim_id, None);
    let invite = invite.await.unwrap().invite_id;
    sync(&b).await;
    let bad_id = json!(bad.to_string());
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        if r["team_id"] == bad_id {
            r["team_id"] = json!("not-a-uuid");
        }
    }));
    // A sync leaves them too, and would take the held replies.
    b.client.inner.teams.stop_worker();
    let redeem = hold_reply(&phoenix, "team_invite_redeem");
    let all_left = AtomicBool::new(false);
    let failing = async {
        let failed = b.client.redeem_invite_link(&pasted).await;
        all_left.store(true, Ordering::SeqCst);
        failed
    };
    let (failed, joined) = tokio::join!(failing, async {
        arrived(&redeem).await;
        // The relay slips in another team, so there are two to leave.
        add_member(&phoenix, extra, kim_id);
        let first = hold_reply(&phoenix, "team_leave");
        redeem.release.notify_one();
        arrived(&first).await;
        let (joined, second) = tokio::join!(b.client.accept_team_invite(invite), async {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            let second = hold_reply(&phoenix, "team_leave");
            first.release.notify_one();
            second
        });
        assert!(!all_left.load(Ordering::SeqCst), "waited for every leave");
        second.release.notify_one();
        joined
    });
    failed.unwrap_err();
    assert_eq!(joined.unwrap().team_id, good);
    assert!(quarantined(&b, bad) && quarantined(&b, extra) && !quarantined(&b, good));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Two quarantined teams Kim is in, and what leaves them, one after the
/// other: her client after a failed redeem, or a sync.
async fn leaving_two(by_a_sync: bool) {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let inner = &b.client.inner;
    // No sync leaves one before both are quarantined.
    let hold = inner.teams.begin_redeem();
    if !by_a_sync {
        inner.teams.stop_worker();
    }
    let both = HashSet::from([
        joined_elsewhere(&phoenix, "One", &[kim_id]),
        joined_elsewhere(&phoenix, "Two", &[kim_id]),
    ]);
    for t in &both {
        inner.pins.quarantine(*t).unwrap();
    }
    let is_in = |t: &Uuid| {
        let st = phoenix.relay.lock();
        (st.teams_fake.teams.get(t)).is_some_and(|t| t.members.contains(&kim_id))
    };
    let leave = hold_reply(&phoenix, "team_leave");
    drop(hold);
    let leaving = async {
        if by_a_sync {
            sync(&b).await;
        } else {
            b.client.leave_quarantined(both.clone()).await;
        }
    };
    let ((), other) = tokio::join!(leaving, async {
        arrived(&leave).await;
        let other = *both.iter().find(|t| is_in(t)).unwrap();
        // An invite into the other one passes its checks meanwhile.
        let redeem = inner.teams.begin_redeem();
        inner.pins.unquarantine(other).unwrap();
        drop(redeem);
        leave.release.notify_one();
        other
    });
    assert!(is_in(&other), "taken out again, by a sync: {by_a_sync}");
    assert!(both.iter().any(|t| !is_in(t)), "the first one was left");
    b.client.shutdown().await;
}

/// While the first of two suspect teams is left, Kim properly joins the
/// other one. She is not taken out of it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_joined_properly_meanwhile_is_not_left() {
    leaving_two(false).await;
    leaving_two(true).await;
}

/// Kim's team is fine, but no sync could pin her yet: right after it was
/// joined or confirmed, or while the relay limits log reads. Her item
/// waits for that, with nothing remembered from before (as after a
/// restart).
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_waits_until_its_sender_is_pinned() {
    use super::share::{acked, drain, enable_mailbox, forge, received};
    use super::share_identity::inject;

    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    enable_mailbox(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "Platform", &[kim_id, sean_id]);
    phoenix.relay.lock().log_get_error = Some("rate_limited");
    know(&a, team);
    sync(&a).await;
    assert!(lists(&a.client.teams_snapshot(), team));
    assert!(a.client.pin(kim_id).unwrap().is_none());
    let origin = phoenix.relay.origin.clone();
    let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
    drain(&a).await;
    assert!(received(&a).is_empty() && !acked(&phoenix, item), "dropped");

    phoenix.relay.lock().log_get_error = None;
    sync(&a).await;
    a.client.mailbox().fetched().await;
    assert_eq!(received(&a).len(), 1);
    assert!(acked(&phoenix, item));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The team list decides whether a sender is known only through an
/// unconfirmed team. When it can't be read, items wait, and one listing
/// asks for it once, however many senders there are.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn items_wait_while_the_team_list_is_unreadable() {
    use super::share::{acked, drain, enable_mailbox, forge, received};
    use super::share_identity::inject;

    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean_id, b, kim_id, _team) = platform(&phoenix).await;
    a.client.inner.teams.synced().await;
    drain(&a).await;
    let origin = phoenix.relay.origin.clone();
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(|r| r["teams"] = json!("?")));
    let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
    let other = inject(&phoenix, forge(&origin, &super::device_b(), Uuid::new_v4()));
    let topic = format!("device:{}", a.client.device_id());
    let before = frames(&phoenix, &topic, "team_list");
    drain(&a).await;
    assert_eq!(frames(&phoenix, &topic, "team_list"), before + 1);
    assert!(received(&a).is_empty());
    assert!(!acked(&phoenix, item) && !acked(&phoenix, other));

    // The next sync that reads the list asks for them.
    phoenix.relay.lock().teams_fake.tamper_list = None;
    sync(&a).await;
    a.client.mailbox().fetched().await;
    assert_eq!(received(&a).len(), 1);
    assert!(
        acked(&phoenix, item) && acked(&phoenix, other),
        "a stranger's"
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// No sync may be due after a listing that could not read the teams, because
/// of the rate limit say: the listing is repeated by itself.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_without_the_team_list_is_repeated() {
    use super::share::{acked, drain, enable_mailbox, forge, received};
    use super::share_identity::inject;

    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean_id, b, kim_id, _team) = platform(&phoenix).await;
    a.client.inner.teams.synced().await;
    drain(&a).await;
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.list_error = Some("rate_limited");
        st.retry_after = Some(1);
    }
    let origin = phoenix.relay.origin.clone();
    let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
    drain(&a).await;
    assert!(!acked(&phoenix, item));
    phoenix.relay.lock().teams_fake.list_error = None;
    wait_until(|| acked(&phoenix, item)).await;
    assert_eq!(received(&a).len(), 1);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The same when the pending list itself can't be read: the push that
/// announced the item is not repeated.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_that_failed_is_repeated() {
    use super::share::{acked, drain, enable_mailbox, forge, received};
    use super::share_identity::inject;

    let phoenix = FakePhoenix::start().await;
    enable_mailbox(&phoenix);
    let (a, _sean_id, b, kim_id, _team) = platform(&phoenix).await;
    a.client.inner.teams.synced().await;
    drain(&a).await;
    let origin = phoenix.relay.origin.clone();
    let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
    phoenix.relay.lock().mailbox_fake.refuse_pending = true;
    drain(&a).await;
    assert!(!acked(&phoenix, item));
    phoenix.relay.lock().mailbox_fake.refuse_pending = false;
    wait_until(|| acked(&phoenix, item)).await;
    assert_eq!(received(&a).len(), 1);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Sean is in a team with Kim, whose log the relay did not serve, so she is
/// not pinned.
#[cfg(not(windows))]
async fn kim_not_pinned(phoenix: &FakePhoenix) -> (Device, Uuid, Device, Uuid, Uuid) {
    enable_teams(phoenix);
    super::share::enable_mailbox(phoenix);
    let (a, sean_id) = sean(phoenix).await;
    let (b, kim_id) = kim(phoenix).await;
    let team = joined_elsewhere(phoenix, "Platform", &[kim_id, sean_id]);
    phoenix.relay.lock().log_get_error = Some("rate_limited");
    know(&a, team);
    sync(&a).await;
    assert!(lists(&a.client.teams_snapshot(), team));
    assert!(a.client.pin(kim_id).unwrap().is_none());
    super::share::drain(&a).await;
    phoenix.relay.lock().log_get_error = None;
    (a, sean_id, b, kim_id, team)
}

/// A sync pins Kim while a listing that began before waits for the team
/// list: her item is delivered, also if that list does not have her.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sender_pinned_while_a_listing_reads_the_teams_is_heard() {
    use super::share::{acked, forge, received};
    use super::share_identity::inject;

    for listed in [true, false] {
        let phoenix = FakePhoenix::start().await;
        let (a, _sean_id, b, kim_id, team) = kim_not_pinned(&phoenix).await;
        let origin = phoenix.relay.origin.clone();
        let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
        if !listed {
            hide(&phoenix, team);
        }
        let list = hold_reply(&phoenix, "team_list");
        a.client.mailbox().request_fetch();
        arrived(&list).await;
        phoenix.relay.lock().teams_fake.tamper_list = None;
        sync(&a).await;
        assert!(a.client.pin(kim_id).unwrap().is_some());
        assert!(!acked(&phoenix, item));
        list.release.notify_one();
        wait_until(|| acked(&phoenix, item)).await;
        assert_eq!(received(&a).len(), 1, "listed: {listed}");
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}

/// The same when the sync comes after the listing judged Kim's item, but
/// before the listing ended.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_during_a_listing_repeats_it() {
    use super::share::{acked, forge, received};
    use super::share_identity::inject;

    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, _team) = kim_not_pinned(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
    // The listing goes on to this one, for which it reads Sean's own log.
    inject(&phoenix, forge(&origin, &super::device_a(), sean_id));
    let log = hold_reply(&phoenix, "device_log_get");
    a.client.mailbox().request_fetch();
    arrived(&log).await;
    assert!(a.client.pin(kim_id).unwrap().is_none(), "judged unpinned");
    sync(&a).await;
    assert!(a.client.pin(kim_id).unwrap().is_some());
    log.release.notify_one();
    wait_until(|| acked(&phoenix, item)).await;
    let ids = received(&a);
    assert!(!ids.is_empty(), "dropped");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A listing the database stopped looked at nothing, so what waited before
/// still does: the next sync asks again.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_repeats_a_listing_that_stopped_early() {
    use super::share::{acked, drain, forge, received};
    use super::share_identity::inject;

    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, _team) = kim_not_pinned(&phoenix).await;
    let origin = phoenix.relay.origin.clone();
    let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
    let db = rusqlite::Connection::open(a.client.inner.pins.db_path()).unwrap();
    db.execute("ALTER TABLE relay_mailbox_seen RENAME TO away", [])
        .unwrap();
    drain(&a).await;
    db.execute("ALTER TABLE away RENAME TO relay_mailbox_seen", [])
        .unwrap();
    assert!(!acked(&phoenix, item));
    sync(&a).await;
    a.client.mailbox().fetched().await;
    assert_eq!(received(&a).len(), 1);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// One item waits for the teams, and the sender of another has a new
/// identity, which a listing reports to the teams. The listing and the sync
/// do not keep asking for each other, whether or not a team has Kim, nor if
/// the relay tells the sync something else: that it has no log of her.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_item_and_a_changed_identity_come_to_rest() {
    use super::client::add_record;
    use super::share::{acked, drain, enable_mailbox, forge};
    use super::share_identity::inject;

    for (teammate, hides_log) in [(true, false), (false, false), (true, true)] {
        let phoenix = FakePhoenix::start().await;
        enable_mailbox(&phoenix);
        let (a, sean_id, b, kim_id, team) = platform(&phoenix).await;
        a.client.inner.teams.synced().await;
        // Someone the relay has no log of, so nobody can pin them.
        let stranger = Uuid::new_v4();
        let other = joined_elsewhere(&phoenix, "Other", &[sean_id, stranger]);
        know(&a, other);
        let m = super::device_mallory();
        let root = add_record(kim_id, &m, &m, 0, [0; 32], "Kim's Mac");
        {
            let mut st = phoenix.relay.lock();
            st.served_logs.insert(kim_id, vec![root]);
            if !teammate {
                let t = st.teams_fake.teams.get_mut(&team).unwrap();
                t.members.retain(|m| *m != kim_id);
            }
        }
        if hides_log {
            phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
                for t in r["teams"].as_array_mut().unwrap() {
                    for m in t["members"].as_array_mut().unwrap() {
                        if m["account_id"] == json!(kim_id.to_string()) {
                            m["head"] = json!(null);
                        }
                    }
                }
            }));
        }
        sync(&a).await;
        let origin = phoenix.relay.origin.clone();
        let waits = inject(&phoenix, forge(&origin, &super::device_b(), stranger));
        let changed = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
        drain(&a).await;
        let changed_identity = |s: &crate::relay::teams::TeamsSnapshot| {
            contact(s, kim_id)
                .is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
        };
        if teammate {
            wait_teams(&a, "Kim's identity change", changed_identity).await;
        }
        let topic = format!("device:{}", a.client.device_id());
        let count = || frames(&phoenix, &topic, "team_list");
        // At rest: nothing asked for two seconds. A slow machine may take a
        // while to get there; a loop never does.
        let quiet = std::time::Duration::from_secs(2);
        let rest = async {
            loop {
                let before = count();
                tokio::time::sleep(quiet).await;
                if count() == before {
                    break;
                }
            }
        };
        tokio::time::timeout(quiet * 10, rest)
            .await
            .unwrap_or_else(|_| panic!("never at rest: {teammate} {hides_log}"));
        assert!(!acked(&phoenix, waits) && !acked(&phoenix, changed));
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}

/// Kim is never pinned: she leaves the team, or its owner removes Sean. Her
/// item does not wait for a team they no longer share.
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_does_not_outlast_the_shared_team() {
    use super::share::{acked, drain, forge, received};
    use super::share_identity::inject;

    for kim_leaves in [true, false] {
        let phoenix = FakePhoenix::start().await;
        let (a, sean_id, b, kim_id, team) = kim_not_pinned(&phoenix).await;
        let origin = phoenix.relay.origin.clone();
        let item = inject(&phoenix, forge(&origin, &super::device_b(), kim_id));
        drain(&a).await;
        assert!(!acked(&phoenix, item));
        let gone = if kim_leaves { kim_id } else { sean_id };
        {
            let mut st = phoenix.relay.lock();
            let t = st.teams_fake.teams.get_mut(&team).unwrap();
            t.members.retain(|m| *m != gone);
        }
        sync(&a).await;
        a.client.mailbox().fetched().await;
        assert!(acked(&phoenix, item), "kim leaves: {kim_leaves}");
        assert!(received(&a).is_empty());
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}
