//! Team invite edge cases from the #1227 review (#1256): tentative link
//! bindings and the local "forget this binding", the pre-redeem snapshot
//! built from the cached team list, and a targeted accept that keeps its
//! membership on a transport error.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::client::add_record;
use super::fake::FakePhoenix;
use super::fake_pages::ListGate;
use super::teams::{
    add_member, contact, enable_teams, kim, platform, report_head, sean, wait_teams, with_param,
};
use super::{device_a, device_c, device_mallory};
use crate::relay::control::RelayUiError;
use crate::relay::device_log::{TrustError, fingerprint_digits, format_fingerprint};
use crate::relay::encoding::b64;
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::pins::VerifiedBy;
use crate::relay::teams::{ContactStatus, ForgetBinding, InviteLink};
use serde_json::json;

fn redeems(p: &FakePhoenix) -> usize {
    p.relay
        .lock()
        .pushes
        .iter()
        .filter(|(_, e, _)| e == "team_invite_redeem")
        .count()
}

/// #1256 item 1: anyone can write a link naming a real account with a
/// made-up secret and the wrong fingerprint. The relay refuses it
/// (`invalid_invite`), and the binding it left stays only tentative
/// (nothing the relay answers drops it, D74): the genuine link from that
/// person replaces it and, once its checks pass, confirms it. A confirmed binding is never replaced by another link
/// (`fingerprint_bound`, nothing sent) until the user forgets it here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_made_up_link_binds_only_tentatively() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let genuine = invite.url.as_ref().unwrap().expose().to_string();
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    let made_up = with_param(&with_param(&genuine, "k", &b64(&[7u8; 32])), "fp", &wrong);

    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&made_up).unwrap())
        .await
        .unwrap_err();
    assert_eq!(
        err.remote_code(),
        Some(&ErrorCode::InvalidInvite),
        "{err:?}"
    );
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(trust.expected_fingerprint.as_deref(), Some(wrong.as_str()));
    assert!(!trust.expected_confirmed, "tentative");
    assert_eq!(trust.refused_reason, None, "nobody refused");

    // The genuine link replaces the tentative binding and confirms it.
    let link = InviteLink::parse(&genuine).unwrap();
    let joined = b.client.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified);
    assert_eq!(joined.team_id, team);
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(
        trust.expected_fingerprint.as_deref(),
        Some(link.inviter_fingerprint.as_str())
    );
    assert!(trust.expected_confirmed);
    let s = wait_teams(&b, "Sean pinned through the link", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(VerifiedBy::Link)
    );

    // Another made-up link cannot replace a confirmed binding: refused
    // before anything is sent, naming both fingerprints.
    let other_team = a.client.create_team("Infra").await.unwrap();
    let invite = a.client.create_link_invite(other_team, None).await.unwrap();
    let second = with_param(invite.url.as_ref().unwrap().expose(), "fp", &wrong);
    let sent = redeems(&phoenix);
    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&second).unwrap())
        .await
        .unwrap_err();
    assert_eq!(
        err,
        RelayError::FingerprintBound {
            bound: format_fingerprint(&link.inviter_fingerprint),
            link: format_fingerprint(&wrong),
        }
    );
    assert_eq!(err.code(), Some("fingerprint_bound"));
    assert_eq!(redeems(&phoenix), sent, "nothing sent");

    // "Forget this binding" is local: it drops the binding only. Sean's pin
    // stays and still checks every redeem, so the wrong fingerprint fails
    // hard against his log and he stays pinned with his own root.
    assert!(b.client.inner.pins.forget_binding(sean_id).unwrap());
    assert_eq!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .expected_fingerprint,
        None
    );
    b.client
        .redeem_invite_link(&InviteLink::parse(&second).unwrap())
        .await
        .unwrap_err();
    assert_eq!(redeems(&phoenix), sent + 1, "sent once forgotten");
    assert_eq!(
        b.client.pin(sean_id).unwrap().map(|p| p.root()),
        Some(device_a().public_identity().ed25519_public),
        "the pin is never replaced by a link"
    );
    let members = phoenix.relay.lock().teams_fake.teams[&other_team]
        .members
        .clone();
    assert!(
        !members.contains(&kim_id),
        "the failed redeem's team was left"
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1256 item 2: the relay hides one of the user's own teams from the
/// `team_list` read just before a redeem, then garbles the redeem's reply.
/// The pre-redeem snapshot includes the client's cached list, so the hidden
/// team does not count as new: it is neither quarantined nor left. The
/// link's own team still is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_hidden_before_a_garbled_redeem_is_not_left() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let home = b.client.create_team("Home").await.unwrap();
    wait_teams(&b, "Home cached", |s| {
        s.teams.iter().any(|t| t.team_id == home)
    })
    .await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();

    // Hidden until the redeem has been handled, visible afterwards.
    let redeemed = Arc::new(AtomicBool::new(false));
    {
        let mut st = phoenix.relay.lock();
        let flag = Arc::clone(&redeemed);
        st.teams_fake.tamper_redeem = Some(Box::new(move |r| {
            flag.store(true, Ordering::SeqCst);
            r["team_id"] = json!("not-a-uuid");
        }));
        let flag = Arc::clone(&redeemed);
        let hidden = home.to_string();
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            if !flag.load(Ordering::SeqCst) {
                r["teams"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|t| t["team_id"] != json!(hidden));
            }
        }));
    }
    b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(redeemed.load(Ordering::SeqCst), "the relay saw the redeem");
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.tamper_redeem = None;
        st.teams_fake.tamper_list = None;
    }
    let quarantined = b.client.inner.pins.quarantined().unwrap();
    assert!(!quarantined.contains(&home), "{quarantined:?}");
    assert!(quarantined.contains(&team), "the link's team is");
    let members = phoenix.relay.lock().teams_fake.teams[&home].members.clone();
    assert_eq!(members, vec![kim_id], "Kim is still in her own team");
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(s.teams.iter().any(|t| t.team_id == home), "{s:#?}");
    assert!(s.teams.iter().all(|t| t.team_id != team), "{s:#?}");
    assert!(b.client.pin(sean_id).unwrap().is_none());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1256 item 3: the reply to a targeted accept is lost. A transport error
/// says nothing about the invite, and a targeted invite carries no
/// fingerprint, so the team the user joined is kept, not quarantined, and
/// the next sync pins the inviter on first use as for any teammate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_targeted_accept_keeps_the_team_on_a_transport_error() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(team, kim_id, None)
        .await
        .unwrap();
    wait_teams(&b, "the invite", |s| {
        s.invites.iter().any(|i| i.invite_id == invite.invite_id)
    })
    .await;
    phoenix.relay.lock().teams_fake.drop_redeem_reply = true;
    let err = b
        .client
        .accept_team_invite(invite.invite_id)
        .await
        .unwrap_err();
    phoenix.relay.lock().teams_fake.drop_redeem_reply = false;
    assert!(err.is_transport(), "{err:?}");

    assert!(b.client.inner.pins.quarantined().unwrap().is_empty());
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert!(members.contains(&kim_id), "Kim kept the membership");
    b.client.refresh_teams();
    let s = wait_teams(&b, "the team shown and Sean pinned on first use", |s| {
        s.teams.iter().any(|t| t.team_id == team)
            && contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(VerifiedBy::FirstUse)
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The companion of the test above: a targeted accept whose reply fails a
/// check (here it does not parse) still quarantines and leaves the team
/// that appeared, and refuses nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_targeted_accept_with_a_garbled_reply_still_quarantines() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(team, kim_id, None)
        .await
        .unwrap();
    wait_teams(&b, "the invite", |s| {
        s.invites.iter().any(|i| i.invite_id == invite.invite_id)
    })
    .await;
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(|r| {
        r["team_id"] = json!("not-a-uuid");
    }));
    let err = b
        .client
        .accept_team_invite(invite.invite_id)
        .await
        .unwrap_err();
    phoenix.relay.lock().teams_fake.tamper_redeem = None;
    assert!(!err.is_transport(), "{err:?}");
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert_eq!(members, vec![sean_id], "Kim left the team again");
    assert_eq!(
        b.client.inner.pins.trust(sean_id).unwrap().refused_reason,
        None,
        "a targeted invite refuses nobody"
    );
    // Listed again by the relay: still hidden.
    add_member(&phoenix, team, kim_id);
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(s.teams.iter().all(|t| t.team_id != team), "{s:#?}");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// D74: a made-up link naming Sean (wrong fingerprint, made-up secret) is
/// refused outright by the relay, and its binding stays: nothing the relay
/// answers weakens a binding. It blocks Sean's genuine targeted invite,
/// naming both fingerprints. The user recovers by typing the fingerprint
/// Sean reads out: the link's is refused as "the relay serves another
/// key", a wrong one changes nothing, and Sean's real one is bound as
/// compared, so his next invite pins him.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_made_up_link_is_recovered_by_typing_the_real_fingerprint() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    let made_up = with_param(
        &with_param(invite.url.as_ref().unwrap().expose(), "k", &b64(&[7u8; 32])),
        "fp",
        &wrong,
    );
    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&made_up).unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.remote_code(), Some(&ErrorCode::InvalidInvite));
    let sean_fp = device_a().public_identity().fingerprint.clone();

    let accept = |n: u8| {
        let (a, b) = (&a, &b);
        async move {
            let t = a
                .client
                .create_targeted_invite(team, kim_id, None)
                .await
                .unwrap();
            wait_teams(b, &format!("invite {n}"), |s| {
                s.invites.iter().any(|i| i.invite_id == t.invite_id)
            })
            .await;
            b.client.accept_team_invite(t.invite_id).await
        }
    };
    let err = accept(1).await.unwrap_err();
    let fps = RelayUiError::from(err)
        .fingerprints
        .expect("both fingerprints");
    assert_eq!(fps.bound, format_fingerprint(&wrong));
    assert_eq!(fps.served, sean_fp);

    assert_eq!(
        b.client.forget_link_binding(sean_id, &wrong).await.unwrap(),
        ForgetBinding::ServedDiffers
    );
    let other = device_c().public_identity().fingerprint.clone();
    assert_eq!(
        b.client.forget_link_binding(sean_id, &other).await.unwrap(),
        ForgetBinding::NoMatch
    );
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(trust.expected_fingerprint.as_deref(), Some(wrong.as_str()));

    assert_eq!(
        b.client
            .forget_link_binding(sean_id, &sean_fp.replace(' ', ""))
            .await
            .unwrap(),
        ForgetBinding::Trusted
    );
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(
        trust.expected_fingerprint,
        Some(fingerprint_digits(&sean_fp))
    );
    assert!(trust.expected_confirmed);
    assert_eq!(trust.refused_reason, None);

    let joined = accept(2).await.unwrap();
    assert_eq!(joined.team_id, team);
    assert!(!b.client.inner.pins.quarantined().unwrap().contains(&team));
    let s = wait_teams(&b, "Sean pinned", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(VerifiedBy::Compared)
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1268 P2-B: where a link binding blocks someone, both fingerprints are
/// shown and "forget this binding" unblocks them. A link with Sean's
/// genuine secret but another fingerprint fails against his log, so Sean
/// is refused. A teammate view and a targeted accept from Sean then carry
/// the bound fingerprint next to the log's. Only typing the fingerprint of
/// the served log lifts the refusal (D74).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_binding_that_blocks_someone_shows_both_fingerprints_until_forgotten() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    let edited = with_param(invite.url.as_ref().unwrap().expose(), "fp", &wrong);
    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&edited).unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            RelayError::Trust(TrustError::FingerprintMismatch { .. })
        ),
        "{err:?}"
    );
    let sean_fp = device_a().public_identity().fingerprint.clone();
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .refused_reason
            .is_some()
    );
    // Retrying the used link is refused outright by the relay; the binding
    // stays, so both fingerprints can still be shown.
    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&edited).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, RelayError::Remote(_)), "{err:?}");
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(trust.expected_fingerprint, Some(wrong.clone()));
    assert!(trust.refused_reason.is_some());

    // A targeted accept from Sean is refused, naming both fingerprints.
    let other = a.client.create_team("Infra").await.unwrap();
    let targeted = a
        .client
        .create_targeted_invite(other, kim_id, None)
        .await
        .unwrap();
    wait_teams(&b, "the invite", |s| {
        s.invites.iter().any(|i| i.invite_id == targeted.invite_id)
    })
    .await;
    let err = b
        .client
        .accept_team_invite(targeted.invite_id)
        .await
        .unwrap_err();
    let ui = RelayUiError::from(err);
    let fps = ui.fingerprints.expect("both fingerprints");
    assert_eq!(fps.bound, format_fingerprint(&wrong));
    assert_eq!(fps.served, sean_fp);

    // Unquarantined (the user rejoins), Sean shows as refused with both.
    b.client.inner.pins.unquarantine(other).unwrap();
    add_member(&phoenix, other, kim_id);
    b.client.refresh_teams();
    let s = wait_teams(&b, "Sean refused", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;
    let ContactStatus::Refused {
        bound_fingerprint,
        served_fingerprint,
        ..
    } = contact(&s, sean_id).unwrap().status.clone()
    else {
        unreachable!()
    };
    assert_eq!(bound_fingerprint, Some(format_fingerprint(&wrong)));
    assert_eq!(served_fingerprint, Some(sean_fp.clone()));

    // Forget (D74): typing the link's fingerprint keeps the refusal; typing
    // the one Sean reads out (his served log's) lifts it, binds it as
    // confirmed and records him as compared.
    assert_eq!(
        b.client.forget_link_binding(sean_id, &wrong).await.unwrap(),
        ForgetBinding::ServedDiffers
    );
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .refused_reason
            .is_some()
    );
    assert_eq!(
        b.client
            .forget_link_binding(sean_id, &sean_fp)
            .await
            .unwrap(),
        ForgetBinding::Trusted
    );
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(
        trust.expected_fingerprint,
        Some(fingerprint_digits(&sean_fp))
    );
    assert_eq!(trust.refused_reason, None);
    // Forgetting requests a sync itself: no manual refresh here.
    let s = wait_teams(&b, "Sean pinned", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(VerifiedBy::Compared)
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1268 P3-1: the relay hides one of Kim's teams for a whole sync, so
/// the cached list drops it, then garbles a redeem's reply. Teams Kim was
/// ever seen in are remembered until she leaves one or it is quarantined,
/// so the hidden team does not count as new and is not left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_hidden_for_a_whole_sync_is_still_known_to_a_failing_redeem() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, _sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let home = b.client.create_team("Home").await.unwrap();
    wait_teams(&b, "Home cached", |s| {
        s.teams.iter().any(|t| t.team_id == home)
    })
    .await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let redeemed = Arc::new(AtomicBool::new(false));
    {
        let mut st = phoenix.relay.lock();
        let flag = Arc::clone(&redeemed);
        st.teams_fake.tamper_redeem = Some(Box::new(move |r| {
            flag.store(true, Ordering::SeqCst);
            r["team_id"] = json!("not-a-uuid");
        }));
        let flag = Arc::clone(&redeemed);
        let hidden = home.to_string();
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            if !flag.load(Ordering::SeqCst) {
                r["teams"]
                    .as_array_mut()
                    .unwrap()
                    .retain(|t| t["team_id"] != json!(hidden));
            }
        }));
    }
    b.client.refresh_teams();
    let s = wait_teams(&b, "Home hidden", |s| {
        !s.teams.iter().any(|t| t.team_id == home)
    })
    .await;
    assert!(!s.teams.iter().any(|t| t.team_id == home));

    b.client.redeem_invite_link(&link).await.unwrap_err();
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.tamper_redeem = None;
        st.teams_fake.tamper_list = None;
    }
    let quarantined = b.client.inner.pins.quarantined().unwrap();
    assert!(!quarantined.contains(&home), "{quarantined:?}");
    assert!(quarantined.contains(&team), "the link's team still is");
    let members = phoenix.relay.lock().teams_fake.teams[&home].members.clone();
    assert!(members.contains(&kim_id), "Kim stays in Home");

    // Leaving a team forgets it.
    b.client.leave_team(home).await.unwrap();
    assert!(!b.client.inner.pins.known_teams().unwrap().contains(&home));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A sync that read `team_list` before Kim left a team, and whose answer
/// arrives after, must not remember that team again: a left team that
/// stays known is never quarantined by a later failing redeem (#1268).
/// The relay tells Kim's device nothing about the leave, so only the
/// leave itself can make that sync stale.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_that_listed_a_team_before_the_leave_does_not_remember_it() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, _kim_id) = kim(&phoenix).await;
    let home = b.client.create_team("Home").await.unwrap();
    wait_teams(&b, "Home cached", |s| {
        s.teams.iter().any(|t| t.team_id == home)
    })
    .await;
    b.client.inner.teams.synced().await;
    assert!(b.client.inner.pins.known_teams().unwrap().contains(&home));

    let gate = Arc::new(ListGate::default());
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.silent_leave = true;
        st.teams_fake.list_gate = Some(Arc::clone(&gate));
    }
    b.client.refresh_teams();
    // The relay has answered the list, with Home in it, but the answer is
    // not back yet.
    gate.arrived.notified().await;
    b.client.leave_team(home).await.unwrap();
    assert!(!b.client.inner.pins.known_teams().unwrap().contains(&home));
    // Nor is it cached any more (the cached list feeds a redeem's baseline
    // too), though no sync has finished and the relay pushed nothing.
    let s = b.client.inner.teams.snapshot();
    assert!(!s.teams.iter().any(|t| t.team_id == home), "{s:?}");
    gate.release.notify_one();
    b.client.inner.teams.synced().await;
    let known = b.client.inner.pins.known_teams().unwrap();
    assert!(
        !known.contains(&home),
        "the stale sync remembered the team Kim left: {known:?}"
    );
    let s = b.client.inner.teams.snapshot();
    assert!(!s.teams.iter().any(|t| t.team_id == home), "{s:?}");
    b.client.shutdown().await;
}

/// #1268 P3-11: Kim pinned Sean through a link, so a binding names Sean's
/// old fingerprint. When Sean's identity changes and Kim accepts the new
/// one after comparing it, the binding moves to the new fingerprint,
/// confirmed: the old one no longer stands in the way of Sean's next link,
/// and a link naming the old one is now the mismatch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accepting_a_key_change_rebinds_the_link_binding() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, _kim_id, _team) = platform(&phoenix).await;
    let old = b.client.inner.pins.trust(sean_id).unwrap();
    assert!(old.expected_confirmed);
    let old_fp = old.expected_fingerprint.unwrap();

    let m = device_mallory();
    let root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(sean_id, vec![root.clone()]);
    report_head(&phoenix, sean_id, &root);
    b.client.refresh_teams();
    let s = wait_teams(&b, "Sean's identity change", |s| {
        contact(s, sean_id)
            .is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
    })
    .await;
    let ContactStatus::IdentityChanged {
        new_fingerprint, ..
    } = contact(&s, sean_id).unwrap().status.clone()
    else {
        unreachable!()
    };
    // The typed forget can't stand in for the key change: the relay now
    // serves a root the pin refuses, so it fails and the binding stays.
    let err = b
        .client
        .forget_link_binding(sean_id, &new_fingerprint)
        .await
        .unwrap_err();
    assert!(
        matches!(err, RelayError::Trust(TrustError::IdentityChanged { .. })),
        "{err:?}"
    );
    assert_eq!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .expected_fingerprint,
        Some(old_fp.clone())
    );
    b.client
        .reverify_contact(sean_id, &new_fingerprint)
        .await
        .unwrap();
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(
        trust.expected_fingerprint,
        Some(fingerprint_digits(&new_fingerprint))
    );
    assert!(trust.expected_confirmed);

    // A link naming the old fingerprint is now refused before sending.
    let team = a.client.create_team("Infra").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let stale = with_param(invite.url.as_ref().unwrap().expose(), "fp", &old_fp);
    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&stale).unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some("fingerprint_bound"), "{err:?}");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// D74, the security review's probe: the relay serves a forged log for
/// Sean against Kim's genuine link, so Sean is refused. Forget with the
/// link's fingerprint (Sean's real one) keeps the refusal ("the relay
/// serves another key") and nothing is pinned; only typing the forged
/// log's own fingerprint, which the real Sean would never read out, pins
/// it, as compared.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forget_never_pins_a_forged_key_without_its_own_fingerprint() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let m = device_mallory();
    let root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(sean_id, vec![root.clone()]);
    report_head(&phoenix, sean_id, &root);
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(
        matches!(
            err,
            RelayError::Trust(TrustError::FingerprintMismatch { .. })
        ),
        "{err:?}"
    );
    let other = a.client.create_team("Other").await.unwrap();
    add_member(&phoenix, other, kim_id);
    b.client.refresh_teams();
    wait_teams(&b, "Sean refused", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;

    assert_eq!(
        b.client
            .forget_link_binding(sean_id, &link.inviter_fingerprint)
            .await
            .unwrap(),
        ForgetBinding::ServedDiffers
    );
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(
        matches!(
            contact(&s, sean_id).unwrap().status,
            ContactStatus::Refused { .. }
        ),
        "still refused"
    );
    assert!(b.client.pin(sean_id).unwrap().is_none(), "nothing pinned");

    let forged = m.public_identity().fingerprint.clone();
    assert_eq!(
        b.client
            .forget_link_binding(sean_id, &forged)
            .await
            .unwrap(),
        ForgetBinding::Trusted
    );
    let s = wait_teams(&b, "the typed key pinned", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(VerifiedBy::Compared)
    );
    assert_eq!(
        b.client.pin(sean_id).unwrap().unwrap().root(),
        m.public_identity().ed25519_public
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// D74, the security review's downgrade probe: the relay answers Kim's
/// genuine link with an outright refusal, then serves a forged log for
/// Sean through another team. The link's binding was kept, so the forged
/// log is refused and never pinned on first use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outright_refusal_keeps_the_binding_against_a_forged_log() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    // A secret the relay does not accept, with Sean's real fingerprint.
    let refused = with_param(invite.url.as_ref().unwrap().expose(), "k", &b64(&[9u8; 32]));
    let err = b
        .client
        .redeem_invite_link(&InviteLink::parse(&refused).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(err, RelayError::Remote(_)), "{err:?}");
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .expected_fingerprint
            .is_some(),
        "kept"
    );

    let m = device_mallory();
    let root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(sean_id, vec![root.clone()]);
    report_head(&phoenix, sean_id, &root);
    let other = a.client.create_team("Other").await.unwrap();
    add_member(&phoenix, other, kim_id);
    b.client.refresh_teams();
    let s = wait_teams(&b, "Sean refused", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;
    assert!(contact(&s, sean_id).unwrap().verified_by.is_none());
    assert!(
        b.client.pin(sean_id).unwrap().is_none(),
        "the forged log is not pinned"
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}
