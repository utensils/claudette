//! Team invite edge cases from the #1227 review (#1256): tentative link
//! bindings and the local "forget this binding", the pre-redeem snapshot
//! built from the cached team list, and a targeted accept that keeps its
//! membership on a transport error.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::fake::FakePhoenix;
use super::teams::{add_member, contact, enable_teams, kim, sean, wait_teams, with_param};
use super::{device_a, device_mallory};
use crate::relay::device_log::{fingerprint_digits, format_fingerprint};
use crate::relay::encoding::b64;
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::pins::VerifiedBy;
use crate::relay::teams::{ContactStatus, InviteLink};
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
/// (`invalid_invite`), and the binding it left is only tentative: the
/// genuine link from that person replaces it and, once its checks pass,
/// confirms it. A confirmed binding is never replaced by another link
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
