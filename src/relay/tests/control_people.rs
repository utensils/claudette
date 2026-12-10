//! The People UI's operations through [`crate::relay::control::RelayControl`]
//! (#1128, #1256): an invite carrying a persisted proposal (with the D67
//! cap checked before anything is sent), a link preview that holds no
//! secret, the local "forget this binding", and a teammate whose identity
//! changed refused before any connect request.

use serde_json::json;
use uuid::Uuid;

use super::client::add_record;
use super::control::{root_with, wait_for};
use super::device_mallory;
use super::fake::FakePhoenix;
use super::teams::{report_head, with_param};
use crate::relay::control::code;
use crate::relay::device_log::{fingerprint_digits, format_fingerprint};
use crate::relay::encoding::RelayOrigin;
use crate::relay::grants::{GrantScope, GrantTarget, PersonGrants};
use crate::relay::teams::ContactStatus;

fn pushes(p: &FakePhoenix, event: &str) -> usize {
    p.relay
        .lock()
        .pushes
        .iter()
        .filter(|(_, e, _)| e == event)
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn people_flow_through_the_control() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().discovery["features"]["teams"] = json!(true);
    let a = root_with(&phoenix, "d1d1d1d1d1d1d1d1", "KQMX2345", "Sean").await;
    let b = root_with(&phoenix, "d2d2d2d2d2d2d2d2", "KQMX2346", "Kim").await;
    let sean = a.control.status().account.unwrap();
    let sean_device = a.control.status().device_id.unwrap();
    let team = a.control.team_create("Platform").await.unwrap();
    wait_for(&a.control, "the team", |s| s.teams.teams.len() == 1).await;
    a.control.team_share_device(&team, true).await.unwrap();

    // D67 in core: a scoped role above Viewer is refused before an invite
    // is created at the relay, so no live link is left behind.
    let scoped = GrantScope::Targets {
        targets: vec![GrantTarget::Workspace("w1".into())],
    };
    let created = pushes(&phoenix, "team_invite_create");
    for role in ["collaborator", "approver", "operator", "owner"] {
        let err = a
            .control
            .team_invite(&team, None, role, scoped.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code, code::SCOPED_ROLE_TOO_HIGH, "{role}");
    }
    let err = a
        .control
        .team_invite(&team, None, "superuser", GrantScope::WholeMachine)
        .await
        .unwrap_err();
    assert_eq!(err.code, code::INVALID_REQUEST);
    assert_eq!(
        pushes(&phoenix, "team_invite_create"),
        created,
        "nothing sent"
    );

    // A whole-machine invite records its proposal with the team.
    let invite = a
        .control
        .team_invite(&team, None, "operator", GrantScope::WholeMachine)
        .await
        .unwrap();
    let url = invite.url.clone().unwrap();
    let grants = PersonGrants::new(
        a.db_path.clone(),
        RelayOrigin::parse(phoenix.relay.origin.as_str()).unwrap(),
    );
    let proposals = grants.open_proposals().unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].invite_id, invite.invite_id);
    assert_eq!(proposals[0].team_id.as_deref(), Some(team.as_str()));
    assert_eq!(proposals[0].target_account_id, None);

    // Kim looks at the link first: the inviter's fingerprint, nothing bound,
    // and no secret in what comes back.
    let preview = b.control.team_inspect_link(&url).unwrap();
    assert_eq!(preview.inviter_account_id, sean.account_id);
    assert_eq!(preview.link_fingerprint, sean.fingerprint);
    assert!(preview.for_this_relay);
    assert_eq!(preview.bound_fingerprint, None);
    let secret = url.split("k=").nth(1).unwrap().split('&').next().unwrap();
    assert!(!serde_json::to_string(&preview).unwrap().contains(secret));

    b.control.team_redeem_link(&url).await.unwrap();
    let preview = b.control.team_inspect_link(&url).unwrap();
    assert_eq!(
        preview.bound_fingerprint.as_deref(),
        Some(sean.fingerprint.as_str())
    );
    assert!(preview.bound_confirmed);
    assert_eq!(
        preview.pinned_fingerprint.as_deref(),
        Some(sean.fingerprint.as_str())
    );
    let s = wait_for(&b.control, "Sean pinned", |s| {
        s.teams.contacts.iter().any(|c| {
            c.account_id.to_string() == sean.account_id && c.status == ContactStatus::Pinned
        })
    })
    .await;
    assert_eq!(s.teams.teams.len(), 1);

    // Another link naming another fingerprint for Sean: the preview shows
    // both, the redeem is refused with `fingerprint_bound` (nothing sent,
    // no secret in the status), and forgetting the binding is local.
    let invite = a.control.team_invite_link(&team, None).await.unwrap();
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    let other = with_param(invite.url.as_ref().unwrap(), "fp", &wrong);
    let preview = b.control.team_inspect_link(&other).unwrap();
    assert!(preview.conflicts());
    assert_eq!(preview.link_fingerprint, format_fingerprint(&wrong));
    let sent = pushes(&phoenix, "team_invite_redeem");
    let err = b.control.team_redeem_link(&other).await.unwrap_err();
    assert_eq!(err.code, "fingerprint_bound");
    assert!(err.message.contains(&sean.fingerprint), "{}", err.message);
    assert_eq!(pushes(&phoenix, "team_invite_redeem"), sent);
    let other_secret = other.split("k=").nth(1).unwrap().split('&').next().unwrap();
    let status = serde_json::to_string(&b.control.status()).unwrap();
    assert!(!status.contains(other_secret), "{status}");
    // Forgetting takes the fingerprint Sean reads out (D74): the other
    // link's is not what the relay serves, so nothing changes; Sean's own
    // keeps his binding, now as a comparison. Nothing is redeemed.
    let err = b
        .control
        .contact_forget_binding(&sean.account_id, &wrong)
        .await
        .unwrap_err();
    assert_eq!(err.code, code::FINGERPRINT_NOT_SERVED);
    assert!(
        b.control
            .contact_forget_binding(&sean.account_id, &sean.fingerprint)
            .await
            .unwrap()
    );
    let preview = b.control.team_inspect_link(&other).unwrap();
    assert_eq!(
        preview.bound_fingerprint.as_deref(),
        Some(sean.fingerprint.as_str())
    );
    assert!(preview.conflicts());
    assert_eq!(pushes(&phoenix, "team_invite_redeem"), sent, "local only");
    assert!(
        b.control
            .contact_forget_binding(&Uuid::new_v4().to_string(), &sean.fingerprint)
            .await
            .is_ok_and(|f| !f)
    );
    // The relay rewrites Sean's root: Kim sees an identity change, and a
    // connect to Sean's shared device is refused before anything is sent.
    let sean_id = Uuid::parse_str(&sean.account_id).unwrap();
    let m = device_mallory();
    let root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(sean_id, vec![root.clone()]);
    report_head(&phoenix, sean_id, &root);
    a.control.team_rename(&team, "Platform 2").await.unwrap();
    wait_for(&b.control, "Sean's identity change", |s| {
        s.teams.contacts.iter().any(|c| {
            c.account_id == sean_id && matches!(c.status, ContactStatus::IdentityChanged { .. })
        })
    })
    .await;
    let requests = pushes(&phoenix, "connect_request");
    let err = b
        .control
        .connect_to_contact(&sean.account_id, &sean_device)
        .await
        .map(|_| ())
        .expect_err("refused");
    assert_eq!(err.code, "identity_changed");
    assert_eq!(
        pushes(&phoenix, "connect_request"),
        requests,
        "nothing sent"
    );
    // A person who is not a teammate is refused too.
    let err = b
        .control
        .connect_to_contact(&Uuid::new_v4().to_string(), &sean_device)
        .await
        .map(|_| ())
        .expect_err("refused");
    assert_eq!(err.code, code::UNKNOWN_DEVICE);
    a.control.shutdown().await;
    b.control.shutdown().await;
}

/// #1268 P2-A: "Confirm access" grants only the person an invite was for.
/// A link's proposal records who was already in the team, so a member who
/// was there before it was made (Kim) cannot be confirmed for it; someone
/// who joined through it (Lee) can. A targeted proposal is for its target
/// only, and only once the team lists them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirm_grants_only_the_person_an_invite_was_for() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().discovery["features"]["teams"] = json!(true);
    let a = root_with(&phoenix, "d1d1d1d1d1d1d1d1", "KQMX2345", "Sean").await;
    let b = root_with(&phoenix, "d2d2d2d2d2d2d2d2", "KQMX2346", "Kim").await;
    let c = root_with(&phoenix, "d3d3d3d3d3d3d3d3", "KQMX2347", "Lee").await;
    let sean = a.control.status().account.unwrap();
    let kim = b.control.status().account.unwrap();
    let lee = c.control.status().account.unwrap();
    let team = a.control.team_create("Platform").await.unwrap();
    wait_for(&a.control, "the team", |s| s.teams.teams.len() == 1).await;
    let grants = PersonGrants::new(
        a.db_path.clone(),
        RelayOrigin::parse(phoenix.relay.origin.as_str()).unwrap(),
    );

    // Kim joins first, through a link with no proposal of interest.
    let first = a.control.team_invite_link(&team, None).await.unwrap();
    b.control
        .team_redeem_link(first.url.as_ref().unwrap())
        .await
        .unwrap();
    let pinned = |s: &crate::relay::control::RelayStatus, who: &str| {
        s.teams
            .contacts
            .iter()
            .any(|c| c.account_id.to_string() == who && c.status == ContactStatus::Pinned)
    };
    wait_for(&a.control, "Kim pinned", |s| pinned(s, &kim.account_id)).await;

    // A link made now records Sean and Kim as already there.
    let link = a
        .control
        .team_invite(&team, None, "operator", GrantScope::WholeMachine)
        .await
        .unwrap();
    let p = grants.invite_proposal(Uuid::parse_str(&link.invite_id).unwrap());
    let prior = p.unwrap().unwrap().prior_member_ids.unwrap();
    assert!(prior.contains(&sean.account_id), "{prior:?}");
    assert!(prior.contains(&kim.account_id), "{prior:?}");

    // Kim, a member before the link existed, cannot be confirmed for it,
    // whatever fingerprint is given.
    let err = a
        .control
        .confirm_invite_grant(
            &grants,
            None,
            &link.invite_id,
            &kim.account_id,
            &kim.fingerprint,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, code::PROPOSAL_EXISTING_MEMBER);
    // Lee is not in the team yet.
    let err = a
        .control
        .confirm_invite_grant(
            &grants,
            None,
            &link.invite_id,
            &lee.account_id,
            &lee.fingerprint,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, code::PROPOSAL_NOT_IN_TEAM);

    // Lee joins through the link: Lee can be confirmed.
    c.control
        .team_redeem_link(link.url.as_ref().unwrap())
        .await
        .unwrap();
    wait_for(&a.control, "Lee pinned", |s| pinned(s, &lee.account_id)).await;
    let grant = a
        .control
        .confirm_invite_grant(
            &grants,
            None,
            &link.invite_id,
            &lee.account_id,
            &lee.fingerprint,
            None,
        )
        .await
        .unwrap();
    assert_eq!(grant.account_id, lee.account_id);
    assert!(
        grants
            .list()
            .unwrap()
            .iter()
            .all(|g| g.account_id != kim.account_id)
    );

    // A targeted invite to Lee's account... is for Lee alone: Kim, though
    // in the team, is the wrong person.
    let team2 = a.control.team_create("Infra").await.unwrap();
    wait_for(&a.control, "Infra", |s| s.teams.teams.len() == 2).await;
    let targeted = a
        .control
        .team_invite(
            &team2,
            Some(&lee.account_id),
            "viewer",
            GrantScope::WholeMachine,
        )
        .await
        .unwrap();
    let err = a
        .control
        .confirm_invite_grant(
            &grants,
            None,
            &targeted.invite_id,
            &kim.account_id,
            &kim.fingerprint,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, code::PROPOSAL_WRONG_PERSON);
    // Lee has not accepted, so the team does not list Lee yet.
    let err = a
        .control
        .confirm_invite_grant(
            &grants,
            None,
            &targeted.invite_id,
            &lee.account_id,
            &lee.fingerprint,
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, code::PROPOSAL_NOT_IN_TEAM);
    a.control.shutdown().await;
    b.control.shutdown().await;
    c.control.shutdown().await;
}
