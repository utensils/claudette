//! Teams on the client (§12, #1125) against the fake relay: invites,
//! TOFU of teammates through their logs, team presence, removal, and a
//! malicious relay substituting a teammate's key or rewriting an invite.

use std::time::Duration;

use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::client::{Device, add_record, next_event, start_device_with, wait_until};
use super::fake::FakePhoenix;
use super::{device_a, device_b, device_c, device_mallory};
use crate::device_identity::{MemoryStore, SecretStore};
use crate::relay::device_log::{DeviceKind, LogError, TrustError, fingerprint_digits};
use crate::relay::encoding::b64;
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::layouts::{InviteAudience, TeamInviteRecord};
use crate::relay::signaling::RelayEvent;
use crate::relay::teams::{ContactStatus, InviteLink, TeamEvent, TeamPresence, TeamsSnapshot};
use crate::remote_access::Role;

pub(super) fn enable_teams(phoenix: &FakePhoenix) {
    phoenix.relay.lock().discovery["features"]["teams"] = json!(true);
}

/// A keychain holding `identity`'s seeds as `instance`'s key for `origin`,
/// so tests can sign as it.
fn store_for(
    seed: [u8; 32],
    x25519: [u8; 32],
    instance: &str,
    origin: &crate::relay::encoding::RelayOrigin,
) -> MemoryStore {
    let store = MemoryStore::new();
    let mut item = vec![1u8];
    item.extend_from_slice(&seed);
    item.extend_from_slice(&x25519);
    store
        .set(
            &crate::relay::identities::origin_account(
                &format!("relay-device-identity:{instance}"),
                origin,
            ),
            &item,
        )
        .unwrap();
    store
}

fn seq(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start + i as u8)
}

/// Sign in a new account as `name`, enrol this device as its root,
/// connect and wait until ready.
async fn member(
    phoenix: &FakePhoenix,
    instance: &str,
    store: MemoryStore,
    code: &str,
    name: &str,
) -> (Device, Uuid) {
    phoenix.relay.lock().invites.insert(code.into());
    let d = start_device_with(phoenix, instance, store).await;
    let account = d.client.sign_in_with_invite(code, name).await.unwrap();
    d.client
        .enrol_as_root(DeviceKind::Desktop, &format!("{name}'s Mac"))
        .await
        .unwrap();
    d.client.connect().await.unwrap();
    d.client.wait_ready(Duration::from_secs(5)).await.unwrap();
    (d, Uuid::parse_str(&account.account_id).unwrap())
}

/// Sean on test device A.
pub(super) async fn sean(phoenix: &FakePhoenix) -> (Device, Uuid) {
    let store = store_for(
        seq(0x00),
        seq(0x20),
        "aaaaaaaaaaaaaaaa",
        &phoenix.relay.origin,
    );
    let (d, a) = member(phoenix, "aaaaaaaaaaaaaaaa", store, "KQMX2345", "Sean").await;
    assert_eq!(
        d.client.device_id(),
        device_a().public_identity().device_id()
    );
    (d, a)
}

/// Kim on test device B.
pub(super) async fn kim(phoenix: &FakePhoenix) -> (Device, Uuid) {
    let store = store_for(
        seq(0x40),
        seq(0x60),
        "bbbbbbbbbbbbbbbb",
        &phoenix.relay.origin,
    );
    let (d, a) = member(phoenix, "bbbbbbbbbbbbbbbb", store, "KQMX2346", "Kim").await;
    assert_eq!(
        d.client.device_id(),
        device_b().public_identity().device_id()
    );
    (d, a)
}

pub(super) async fn wait_teams(
    d: &Device,
    what: &str,
    pred: impl Fn(&TeamsSnapshot) -> bool,
) -> TeamsSnapshot {
    let mut rx = d.client.teams();
    let r = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            {
                let s = rx.borrow_and_update();
                if pred(&s) {
                    return s.clone();
                }
            }
            if rx.changed().await.is_err() {
                panic!("teams watch closed");
            }
        }
    })
    .await;
    match r {
        Ok(s) => s,
        Err(_) => panic!(
            "timed out waiting for {what}: {:#?}",
            d.client.teams_snapshot()
        ),
    }
}

/// `url` with the fragment parameter `key` set to `value`.
pub(super) fn with_param(url: &str, key: &str, value: &str) -> String {
    let (head, frag) = url.split_once('#').unwrap();
    let mut found = false;
    let mut parts: Vec<String> = frag
        .split('&')
        .map(|p| match p.split_once('=') {
            Some((k, _)) if k == key => {
                found = true;
                format!("{key}={value}")
            }
            _ => p.to_string(),
        })
        .collect();
    if !found {
        parts.push(format!("{key}={value}"));
    }
    format!("{head}#{}", parts.join("&"))
}

pub(super) fn contact(
    s: &TeamsSnapshot,
    account: Uuid,
) -> Option<&crate::relay::teams::ContactView> {
    s.contacts.iter().find(|c| c.account_id == account)
}

/// Make the relay report `entry` as `account`'s head in `team_list`, as a
/// relay consistent with the log it serves would.
pub(super) fn report_head(
    phoenix: &FakePhoenix,
    account: Uuid,
    entry: &crate::relay::device_log::LogEntry,
) {
    let head = json!({"seq": entry.seq, "hash": b64(&entry.hash())});
    let acct = account.to_string();
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        for t in r["teams"].as_array_mut().unwrap() {
            for m in t["members"].as_array_mut().unwrap() {
                if m["account_id"] == json!(acct) {
                    m["head"] = head.clone();
                }
            }
        }
    }));
}

/// Sean's team "Platform" with Kim in it through a link invite. Sean's
/// device is shared; Kim pinned Sean through the link and Sean accepted
/// Kim's fingerprint.
pub(super) async fn platform(phoenix: &FakePhoenix) -> (Device, Uuid, Device, Uuid, Uuid) {
    enable_teams(phoenix);
    let (a, sean_id) = sean(phoenix).await;
    let (b, kim_id) = kim(phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    a.client.share_device_with_team(team, true).await.unwrap();
    let invite = a
        .client
        .create_link_invite(team, Some(Role::Viewer))
        .await
        .unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = b.client.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified);
    wait_teams(&a, "Kim pinned", |s| {
        contact(s, kim_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    (a, sean_id, b, kim_id, team)
}

/// The whole happy path: a link invite carries the inviter's account
/// fingerprint, the invitee pins the inviter only because it matches, the
/// inviter holds the invitee as a first contact with the proposed role,
/// and the shared device shows up with team presence on both sides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn link_invite_pins_the_inviter_and_shares_presence() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (mut b, kim_id) = kim(&phoenix).await;

    let team = a.client.create_team("Platform").await.unwrap();
    let s = wait_teams(&a, "the new team", |s| s.teams.len() == 1).await;
    assert!(s.available);
    assert!(s.teams[0].is_owner);
    assert_eq!(s.teams[0].name, "Platform");
    a.client.share_device_with_team(team, true).await.unwrap();

    let invite = a
        .client
        .create_link_invite(team, Some(Role::Collaborator))
        .await
        .unwrap();
    let url = invite.url.as_ref().unwrap().expose().to_string();
    let sean_fp = a
        .client
        .own_pin()
        .unwrap()
        .unwrap()
        .log()
        .account_fingerprint();
    assert!(url.contains(&format!("fp={}", fingerprint_digits(&sean_fp))));
    assert!(url.starts_with(&format!(
        "{}/i/{}#v=2&k=",
        phoenix.relay.origin.as_str(),
        invite.invite_id
    )));
    assert!(url.ends_with(&format!("&a={sean_id}&t={team}")), "{url}");

    let link = InviteLink::parse(&url).unwrap();
    let joined = b.client.redeem_invite_link(&link).await.unwrap();
    assert_eq!(joined.team_id, team);
    assert_eq!(joined.name, "Platform");
    assert_eq!(joined.inviter_account_id, sean_id);
    assert_eq!(joined.inviter_fingerprint, sean_fp);
    assert!(joined.inviter_verified);
    assert!(
        b.client.pin(sean_id).unwrap().is_some(),
        "the inviter is pinned"
    );

    // Kim sees Sean verified and Sean's shared device online.
    let s = wait_teams(&b, "Sean's device online", |s| {
        s.teams
            .iter()
            .any(|t| t.devices.iter().any(|d| d.online.is_some()))
    })
    .await;
    let c = contact(&s, sean_id).unwrap();
    assert_eq!(c.status, ContactStatus::Pinned);
    assert_eq!(c.fingerprint.as_deref(), Some(sean_fp.as_str()));
    let d = &s.teams[0].devices[0];
    assert_eq!(d.device_id, device_a().public_identity().device_id());
    assert_eq!(
        d.name, "Sean's Mac",
        "the name comes from Sean's verified log"
    );
    assert!(!d.own_account);
    assert_eq!(s.teams[0].presence, TeamPresence::Joined);
    assert!(!s.teams[0].is_owner);

    // Sean pins Kim on first use (§6.7), with the role he proposed and
    // Kim's fingerprint to compare.
    let s = wait_teams(&a, "Kim pinned", |s| {
        contact(s, kim_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    let c = contact(&s, kim_id).unwrap();
    assert_eq!(c.proposed_role, Some(Role::Collaborator));
    let kim_fp = b
        .client
        .own_pin()
        .unwrap()
        .unwrap()
        .log()
        .account_fingerprint();
    assert_eq!(c.fingerprint.as_deref(), Some(kim_fp.as_str()));
    assert_eq!(
        a.client
            .pin(kim_id)
            .unwrap()
            .unwrap()
            .log()
            .account_fingerprint(),
        kim_fp,
        "pinned from Kim's verified log"
    );
    assert_eq!(
        c.verified_by,
        Some(crate::relay::pins::VerifiedBy::FirstUse)
    );
    assert!(
        !a.client
            .contact_fingerprint_matches(kim_id, &sean_fp)
            .unwrap()
    );
    assert!(
        a.client
            .contact_fingerprint_matches(kim_id, &kim_fp)
            .unwrap()
    );
    // Persisted: a fresh sync reads it back from the database.
    a.client.refresh_teams();
    a.client.inner.teams.synced().await;
    let s = a.client.teams_snapshot();
    assert_eq!(
        contact(&s, kim_id).unwrap().verified_by,
        Some(crate::relay::pins::VerifiedBy::Compared)
    );

    // A rename by the owner reaches Kim as a push and in the list.
    a.client.rename_team(team, "Platform team").await.unwrap();
    next_event(&mut b.events, |e| {
        matches!(e, RelayEvent::Team(TeamEvent::Renamed { name, .. }) if name == "Platform team")
    })
    .await;
    wait_teams(&b, "the new name", |s| {
        s.teams.iter().any(|t| t.name == "Platform team")
    })
    .await;
    // Only the owner renames.
    let err = b.client.rename_team(team, "Mine").await.unwrap_err();
    assert_eq!(err.remote_code(), Some(&ErrorCode::Unauthorized));

    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Acceptance (§12.3): a link whose fingerprint is not the inviter's
/// account is a hard failure. Nothing is pinned and the invitee leaves
/// the team it was just let into.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invite_link_fingerprint_mismatch_is_refused() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let url = invite.url.as_ref().unwrap().expose().to_string();
    // The fingerprint of another account (Mallory's root).
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    let link = InviteLink::parse(&with_param(&url, "fp", &wrong)).unwrap();

    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(
        matches!(
            err,
            RelayError::Trust(TrustError::FingerprintMismatch { .. })
        ),
        "{err:?}"
    );
    assert_eq!(err.code(), Some("identity_changed"));
    assert!(b.client.pin(sean_id).unwrap().is_none(), "nothing pinned");
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert_eq!(members, vec![sean_id], "Kim left the team again");

    // The relay keeps Kim in the team anyway: the team is quarantined, so
    // it is never shown, Sean is not pinned on first use through it, and
    // Kim leaves it again.
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));
    phoenix
        .relay
        .lock()
        .teams_fake
        .teams
        .get_mut(&team)
        .unwrap()
        .members
        .push(kim_id);
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(s.teams.iter().all(|t| t.team_id != team), "{s:#?}");
    assert!(contact(&s, sean_id).is_none(), "{s:#?}");
    assert!(b.client.pin(sean_id).unwrap().is_none(), "nothing pinned");
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert_eq!(members, vec![sean_id], "Kim left the quarantined team");

    // Sean's log contradicted the link: he is refused, persistently.
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .refused_reason
            .is_some()
    );
    // The failed redeem left its fingerprint bound only tentatively
    // (#1256): Sean's genuine link replaces it, its checks pass, and that
    // lifts the refusal and pins him through the link.
    assert!(
        !b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .expected_confirmed
    );
    let team2 = a.client.create_team("Infra").await.unwrap();
    let invite = a.client.create_link_invite(team2, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = b.client.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified);
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(
        trust.expected_fingerprint.as_deref(),
        Some(link.inviter_fingerprint.as_str())
    );
    assert!(trust.expected_confirmed, "a passing redeem confirms it");
    assert_eq!(trust.refused_reason, None, "the refusal is lifted");
    assert_eq!(
        b.client.pin(sean_id).unwrap().map(|p| p.root()),
        Some(device_a().public_identity().ed25519_public)
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A link names its inviter's fingerprint. If the redeem's checks never
/// complete (the relay dropped the reply's follow-up), the inviter met
/// through the team is pinned on first use only if its log matches.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_fingerprint_binds_a_first_use_pin_through_the_team() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    b.client
        .inner
        .pins
        .expect_fingerprint(sean_id, &wrong)
        .unwrap();
    phoenix
        .relay
        .lock()
        .teams_fake
        .teams
        .get_mut(&team)
        .unwrap()
        .members
        .push(kim_id);
    confirm(&b, team).await;
    let s = wait_teams(&b, "Sean refused", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;
    assert!(s.teams[0].devices.is_empty());
    assert!(b.client.pin(sean_id).unwrap().is_none(), "nothing pinned");
    // Both fingerprints, formatted, for the user to compare (#1268).
    let ContactStatus::Refused {
        bound_fingerprint,
        served_fingerprint,
        ..
    } = contact(&s, sean_id).unwrap().status.clone()
    else {
        unreachable!()
    };
    assert_eq!(
        bound_fingerprint,
        Some(crate::relay::device_log::format_fingerprint(&wrong))
    );
    assert_eq!(
        served_fingerprint.as_deref(),
        Some(device_a().public_identity().fingerprint.as_str())
    );

    // With the right fingerprint the same path pins.
    // (A bound fingerprint is never replaced; start over for this path.)
    unbind(&b, sean_id);
    let right = fingerprint_digits(&device_a().public_identity().fingerprint);
    b.client
        .inner
        .pins
        .expect_fingerprint(sean_id, &right)
        .unwrap();
    b.client.refresh_teams();
    wait_teams(&b, "Sean pinned", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Kim's client launched again on the same database (the keychain is
/// rebuilt from the same seeds; tokens are recovered with the device key).
pub(super) async fn restart_kim(phoenix: &FakePhoenix, b: Device) -> Device {
    let path = b.client.inner.pins.db_path().to_path_buf();
    b.client.shutdown().await;
    let relay = phoenix.relay.clone();
    let db_path = path.clone();
    let client = crate::relay::RelayClient::start_if_enabled(&path, move || {
        Ok(crate::relay::client::RelayDeps {
            http: std::sync::Arc::new(relay),
            store: std::sync::Arc::new(store_for(
                seq(0x40),
                seq(0x60),
                "bbbbbbbbbbbbbbbb",
                &phoenix.relay.origin,
            )),
            identity_account: "relay-device-identity:bbbbbbbbbbbbbbbb".into(),
            db_path,
            app_version: "0.31.0-test".into(),
            channels: super::client::client_config(),
            clock: None,
        })
    })
    .await
    .unwrap()
    .unwrap();
    client.connect().await.unwrap();
    client.wait_ready(Duration::from_secs(5)).await.unwrap();
    let events = client.events();
    Device {
        _dir: b._dir,
        client,
        events,
    }
}

/// Drop what this device persisted about `account` (test only), as if no
/// link had ever named it.
pub(super) fn unbind(d: &Device, account: Uuid) {
    rusqlite::Connection::open(d.client.inner.pins.db_path())
        .unwrap()
        .execute(
            "DELETE FROM relay_contact_trust WHERE account_id = ?1",
            [account.to_string()],
        )
        .unwrap();
}

/// A team the relay lists that none of `members`' devices here created or
/// joined. The first one owns it.
pub(super) fn joined_elsewhere(phoenix: &FakePhoenix, name: &str, members: &[Uuid]) -> Uuid {
    let id = Uuid::new_v4();
    let team = super::fake_teams::FakeTeam {
        name: name.into(),
        owner: members[0],
        members: members.to_vec(),
        shared: Vec::new(),
    };
    phoenix.relay.lock().teams_fake.teams.insert(id, team);
    id
}

/// The relay lists `team`, and the user confirms it on `d` (D105).
pub(super) async fn confirm(d: &Device, team: Uuid) {
    d.client.refresh_teams();
    wait_teams(d, "the team to confirm", |s| {
        s.unconfirmed.iter().any(|t| t.team_id == team)
    })
    .await;
    d.client.confirm_teams(&[team]).unwrap();
}

/// `team` is known on `d`, as if another process on its database had
/// confirmed it.
pub(super) fn know(d: &Device, team: Uuid) {
    let team = std::collections::HashSet::from([team]);
    d.client.inner.pins.remember_teams(&team).unwrap();
}

pub(super) fn add_member(phoenix: &FakePhoenix, team: Uuid, account: Uuid) {
    phoenix
        .relay
        .lock()
        .teams_fake
        .teams
        .get_mut(&team)
        .unwrap()
        .members
        .push(account);
}

/// #1227 P2-A, probe 1: the relay substitutes Sean's key and rewrites the
/// redeem reply's inviter and team, so the link's fingerprint would be
/// bound to another account and the team left would be another one. The
/// link binds the fingerprint to Sean before the redeem, and the
/// team that really appeared is quarantined: Sean is never pinned with
/// the substituted key, not even once the quarantine is lifted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewritten_redeem_reply_cannot_redirect_the_link_fingerprint() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let sean_fp = link.inviter_fingerprint.clone();

    let m = device_mallory();
    let fake_root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(sean_id, vec![fake_root.clone()]);
    report_head(&phoenix, sean_id, &fake_root);
    let decoy = Uuid::new_v4().to_string();
    let elsewhere = Uuid::new_v4().to_string();
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        r["inviter"]["account_id"] = json!(decoy);
        r["team_id"] = json!(elsewhere);
    }));
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("team invite inviter is not the link's")
    );
    phoenix.relay.lock().teams_fake.tamper_redeem = None;

    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert_eq!(
        trust.expected_fingerprint.as_deref(),
        Some(sean_fp.as_str())
    );
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert_eq!(members, vec![sean_id], "Kim left the team that appeared");
    assert!(b.client.pin(sean_id).unwrap().is_none());

    // Without the quarantine, the binding alone still refuses the
    // substituted key.
    b.client.inner.pins.unquarantine(team).unwrap();
    add_member(&phoenix, team, kim_id);
    confirm(&b, team).await;
    wait_teams(&b, "Sean refused", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;
    assert!(b.client.pin(sean_id).unwrap().is_none(), "never pinned");

    // The tampering did not lock the real Sean out: once the relay serves
    // his real log, the link's binding pins him.
    {
        let mut st = phoenix.relay.lock();
        st.served_logs.remove(&sean_id);
        st.teams_fake.tamper_list = None;
    }
    b.client.refresh_teams();
    let s = wait_teams(&b, "Sean pinned through the link's binding", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(crate::relay::pins::VerifiedBy::Link)
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1227 P2-A, probe 2: a reply whose `team_id` does not parse binds no
/// team from the reply, but the team that appeared since the redeem began
/// is quarantined and left. Also when that team is not the one the link
/// names (the second pass), so the comparison with the list taken before
/// the redeem catches it on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unparsable_redeem_reply_quarantines_the_new_team() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    for other_team in [false, true] {
        let team = a.client.create_team("Platform").await.unwrap();
        let invite = a.client.create_link_invite(team, None).await.unwrap();
        let url = invite.url.as_ref().unwrap().expose().to_string();
        let url = if other_team {
            with_param(&url, "t", &Uuid::new_v4().to_string())
        } else {
            url
        };
        let link = InviteLink::parse(&url).unwrap();
        phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(|r| {
            r["team_id"] = json!("not-a-uuid");
        }));
        b.client.redeem_invite_link(&link).await.unwrap_err();
        phoenix.relay.lock().teams_fake.tamper_redeem = None;
        assert!(
            b.client.inner.pins.quarantined().unwrap().contains(&team),
            "other team: {other_team}"
        );
        let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
        assert_eq!(members, vec![sean_id], "other team: {other_team}");
        // Listed again by the relay: still hidden, and left again.
        add_member(&phoenix, team, kim_id);
        b.client.refresh_teams();
        b.client.inner.teams.synced().await;
        let s = b.client.teams_snapshot();
        assert!(
            s.teams.iter().all(|t| t.team_id != team),
            "other team: {other_team} {s:#?}"
        );
        assert!(
            b.client.pin(sean_id).unwrap().is_none(),
            "other team: {other_team}"
        );
        let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
        assert_eq!(members, vec![sean_id], "other team: {other_team}");
    }
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1227 P2-A, probe 2 with one more relay move: the reply does not parse
/// and the relay also leaves the team out of the list read after the
/// failure. The link's own team is quarantined anyway.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_new_team_is_quarantined_through_the_link() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let hidden = team.to_string();
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.tamper_redeem = Some(Box::new(|r| {
            r["team_id"] = json!("not-a-uuid");
        }));
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            r["teams"]
                .as_array_mut()
                .unwrap()
                .retain(|t| t["team_id"] != json!(hidden));
        }));
    }
    b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.tamper_redeem = None;
        st.teams_fake.tamper_list = None;
    }
    add_member(&phoenix, team, kim_id);
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(s.teams.iter().all(|t| t.team_id != team), "{s:#?}");
    assert!(b.client.pin(sean_id).unwrap().is_none());
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert!(!members.contains(&kim_id), "Kim left the hidden team");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A genuine invite to a team an earlier failed redeem quarantined joins
/// it for good: the redeem lifts the quarantine, and no sync leaves the
/// team while the redeem runs or after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_genuine_redeem_rejoins_a_quarantined_team() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(|r| {
        r["team_id"] = json!("not-a-uuid");
    }));
    b.client.redeem_invite_link(&link).await.unwrap_err();
    phoenix.relay.lock().teams_fake.tamper_redeem = None;
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));

    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = b.client.redeem_invite_link(&link).await.unwrap();
    assert_eq!(joined.team_id, team);
    assert!(!b.client.inner.pins.quarantined().unwrap().contains(&team));
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert!(members.contains(&kim_id), "Kim is still in the team");
    let s = wait_teams(&b, "the team shown with Sean pinned", |s| {
        s.teams.iter().any(|t| t.team_id == team)
            && contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(crate::relay::pins::VerifiedBy::Link)
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1227 P2-A: what a refused redeem decided survives a restart. The
/// relay substitutes Sean's key, so his log contradicts the genuine link:
/// Sean is refused, the link's fingerprint stays bound to him and the team
/// is quarantined. After a restart, and with the relay serving his real
/// log again, Sean met through another team is still refused (the refusal
/// alone decides it: the log would match the bound fingerprint), and the
/// quarantined team is still left. A new link with the same fingerprint
/// then lifts the refusal and pins Sean, shown as verified by the link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusals_and_quarantine_survive_a_restart() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let m = device_mallory();
    let fake_root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(sean_id, vec![fake_root.clone()]);
    report_head(&phoenix, sean_id, &fake_root);
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(
        matches!(
            err,
            RelayError::Trust(TrustError::FingerprintMismatch { .. })
        ),
        "{err:?}"
    );

    let b = restart_kim(&phoenix, b).await;
    let trust = b.client.inner.pins.trust(sean_id).unwrap();
    assert!(trust.refused_reason.is_some(), "{trust:?}");
    assert_eq!(
        trust.expected_fingerprint.as_deref(),
        Some(link.inviter_fingerprint.as_str())
    );
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));

    {
        let mut st = phoenix.relay.lock();
        st.served_logs.remove(&sean_id);
        st.teams_fake.tamper_list = None;
    }
    let other = a.client.create_team("Infra").await.unwrap();
    add_member(&phoenix, other, kim_id);
    add_member(&phoenix, team, kim_id);
    confirm(&b, other).await;
    let s = wait_teams(&b, "Sean refused after the restart", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;
    assert!(s.teams.iter().all(|t| t.team_id != team), "{s:#?}");
    assert!(b.client.pin(sean_id).unwrap().is_none());
    b.client.inner.teams.synced().await;
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert_eq!(members, vec![sean_id], "the quarantined team is left again");

    let third = a.client.create_team("Ops").await.unwrap();
    let invite = a.client.create_link_invite(third, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let joined = b.client.redeem_invite_link(&link).await.unwrap();
    assert!(joined.inviter_verified);
    let s = wait_teams(&b, "Sean pinned through the link", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().verified_by,
        Some(crate::relay::pins::VerifiedBy::Link)
    );
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .refused_reason
            .is_none()
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1227 P3 (reviewer A): a rewritten reply names an innocent third
/// account as the inviter and one of this account's own teams, in the
/// reply and in a forged record. Nothing the relay alone named is refused
/// or quarantined: the third account is not refused, the own team is not
/// left; only the team that really appeared is quarantined.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewritten_reply_cannot_refuse_a_third_account_or_leave_an_own_team() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, own_team) = platform(&phoenix).await;
    let innocent = Uuid::new_v4();
    let team = a.client.create_team("Infra").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let forged = TeamInviteRecord {
        relay_origin: phoenix.relay.origin.as_str().to_string(),
        invite_id: invite.invite_id,
        team_id: own_team,
        inviter_account_id: innocent,
        inviter_device_id: device_mallory().public_identity().ed25519_public,
        audience: InviteAudience::Link {
            secret_hash: Sha256::digest(link.secret()).into(),
        },
        expires_at: invite.expires_at,
    }
    .to_bytes();
    let sig = device_mallory().sign(&forged);
    let (inn, own) = (innocent.to_string(), own_team.to_string());
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        r["invite"]["record"] = json!(b64(&forged));
        r["invite"]["signature"] = json!(b64(&sig));
        r["inviter"]["account_id"] = json!(inn);
        r["team_id"] = json!(own);
    }));
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("team invite inviter is not the link's")
    );
    phoenix.relay.lock().teams_fake.tamper_redeem = None;

    assert!(
        b.client
            .inner
            .pins
            .trust(innocent)
            .unwrap()
            .refused_reason
            .is_none(),
        "the third account is not refused"
    );
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .refused_reason
            .is_none(),
        "nor the link's account, whose log was never contradicted"
    );
    let quarantined = b.client.inner.pins.quarantined().unwrap();
    assert!(!quarantined.contains(&own_team), "{quarantined:?}");
    assert!(quarantined.contains(&team), "{quarantined:?}");
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let members = phoenix.relay.lock().teams_fake.teams[&own_team]
        .members
        .clone();
    assert!(members.contains(&kim_id), "Kim is still in her own team");
    assert!(
        b.client
            .teams_snapshot()
            .teams
            .iter()
            .any(|t| t.team_id == own_team)
    );
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert!(!members.contains(&kim_id), "the team that appeared is left");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay cannot rewrite a redeemed invite: a record with another
/// secret hash (even one the inviter really signed), a forged signature,
/// or a record for another team are refused, and the invitee leaves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewritten_invite_record_is_refused() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, _) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();

    // 1. Same invite id, another secret hash, validly signed by Sean's
    //    device: only the SHA-256 check catches it.
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let forged = TeamInviteRecord {
        relay_origin: phoenix.relay.origin.as_str().to_string(),
        invite_id: invite.invite_id,
        team_id: team,
        inviter_account_id: sean_id,
        inviter_device_id: device_a().public_identity().ed25519_public,
        audience: InviteAudience::Link {
            secret_hash: [0x42; 32],
        },
        expires_at: invite.expires_at,
    }
    .to_bytes();
    let sig = device_a().sign(&forged);
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        r["invite"]["record"] = json!(b64(&forged));
        r["invite"]["signature"] = json!(b64(&sig));
    }));
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert_eq!(err, RelayError::Mismatch("team invite secret"));
    assert!(b.client.pin(sean_id).unwrap().is_none());

    // 2. The real record with a signature the relay made up.
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(|r| {
        r["invite"]["signature"] = json!(b64(&device_mallory().sign(b"x")));
    }));
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(matches!(err, RelayError::Signature(_)), "{err:?}");

    // 3. The reply names another team than the record.
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let other = Uuid::new_v4().to_string();
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        r["team_id"] = json!(other);
    }));
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("team invite team is not the link's")
    );

    // 4. A record correctly signed, but by a device that is not active in
    //    Sean's log (the relay's own key, named as the inviter device).
    //    A fresh team: the cases above quarantined the first one.
    let team = a.client.create_team("Infra").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
    let forged = TeamInviteRecord {
        relay_origin: phoenix.relay.origin.as_str().to_string(),
        invite_id: invite.invite_id,
        team_id: team,
        inviter_account_id: sean_id,
        inviter_device_id: device_mallory().public_identity().ed25519_public,
        audience: InviteAudience::Link {
            secret_hash: Sha256::digest(link.secret()).into(),
        },
        expires_at: invite.expires_at,
    }
    .to_bytes();
    let sig = device_mallory().sign(&forged);
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        r["invite"]["record"] = json!(b64(&forged));
        r["invite"]["signature"] = json!(b64(&sig));
    }));
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(
        matches!(err, RelayError::Trust(TrustError::DeviceNotActive { .. })),
        "{err:?}"
    );

    // 5-7. A record Sean's device really signed, for another relay, for
    //    another invite id, or a reply naming another inviter account.
    let sean_dev = device_a().public_identity().ed25519_public;
    let signed = |origin: &str, invite_id: Uuid, link: &InviteLink, expires_at: u64| {
        let rec = TeamInviteRecord {
            relay_origin: origin.to_string(),
            invite_id,
            team_id: team,
            inviter_account_id: sean_id,
            inviter_device_id: sean_dev,
            audience: InviteAudience::Link {
                secret_hash: Sha256::digest(link.secret()).into(),
            },
            expires_at,
        }
        .to_bytes();
        let sig = device_a().sign(&rec);
        (rec, sig)
    };
    let origin = phoenix.relay.origin.as_str().to_string();
    for case in ["origin", "invite id", "inviter"] {
        let invite = a.client.create_link_invite(team, None).await.unwrap();
        let link = InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap();
        let (rec, sig) = match case {
            "origin" => signed(
                "https://relay.example.com",
                invite.invite_id,
                &link,
                invite.expires_at,
            ),
            "invite id" => signed(&origin, Uuid::new_v4(), &link, invite.expires_at),
            _ => signed(&origin, invite.invite_id, &link, invite.expires_at),
        };
        let other = Uuid::new_v4().to_string();
        phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
            r["invite"]["record"] = json!(b64(&rec));
            r["invite"]["signature"] = json!(b64(&sig));
            if case == "inviter" {
                r["inviter"]["account_id"] = json!(other);
            }
        }));
        let err = b.client.redeem_invite_link(&link).await.unwrap_err();
        let want = match case {
            "origin" => "team invite is for another relay",
            "invite id" => "team invite id",
            _ => "team invite inviter is not the link's",
        };
        assert_eq!(err, RelayError::Mismatch(want), "{case}");
    }

    assert!(b.client.pin(sean_id).unwrap().is_none());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A targeted invite the relay serves to the wrong account: the record,
/// though Sean signed it, targets someone else, so accepting it is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_targeted_invite_for_another_account_is_refused() {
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
    let rec = TeamInviteRecord {
        relay_origin: phoenix.relay.origin.as_str().to_string(),
        invite_id: invite.invite_id,
        team_id: team,
        inviter_account_id: sean_id,
        inviter_device_id: device_a().public_identity().ed25519_public,
        audience: InviteAudience::Account(Uuid::new_v4()),
        expires_at: invite.expires_at,
    }
    .to_bytes();
    let sig = device_a().sign(&rec);
    phoenix.relay.lock().teams_fake.tamper_redeem = Some(Box::new(move |r| {
        r["invite"]["record"] = json!(b64(&rec));
        r["invite"]["signature"] = json!(b64(&sig));
    }));
    let err = b
        .client
        .accept_team_invite(invite.invite_id)
        .await
        .unwrap_err();
    assert_eq!(err, RelayError::Mismatch("team invite audience"));
    assert!(b.client.pin(sean_id).unwrap().is_none());

    // The relay alone named Sean here (no link vouches for him): he is
    // not refused. The team that appeared is quarantined and left.
    assert!(
        b.client
            .inner
            .pins
            .trust(sean_id)
            .unwrap()
            .refused_reason
            .is_none()
    );
    assert!(b.client.inner.pins.quarantined().unwrap().contains(&team));
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert!(!members.contains(&kim_id), "Kim left the team");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A link's fingerprint is checked even when the inviter is already
/// pinned: a wrong one is refused, not waved through by the pin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wrong_link_fingerprint_is_refused_for_a_pinned_inviter() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, _, _) = platform(&phoenix).await;
    assert!(b.client.pin(sean_id).unwrap().is_some());
    let team = a.client.create_team("Infra").await.unwrap();
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let url = invite.url.as_ref().unwrap().expose().to_string();
    let wrong = fingerprint_digits(&device_mallory().public_identity().fingerprint);
    let link = InviteLink::parse(&with_param(&url, "fp", &wrong)).unwrap();
    // The fingerprint Sean's first link bound, and its passing redeem
    // confirmed, stands (#1256).
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(
        matches!(err, RelayError::FingerprintBound { .. }),
        "{err:?}"
    );
    // Without that binding, the log itself refuses the link.
    unbind(&b, sean_id);
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(
        matches!(
            err,
            RelayError::Trust(TrustError::FingerprintMismatch { .. })
        ),
        "{err:?}"
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// While a redeem runs, no teammate is pinned on first use: the team the
/// redeem joins already lists the inviter before its checks have run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_first_use_pin_while_a_redeem_runs() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let hold = b.client.inner.teams.begin_redeem();
    phoenix
        .relay
        .lock()
        .teams_fake
        .teams
        .get_mut(&team)
        .unwrap()
        .members
        .push(kim_id);
    know(&b, team);
    b.client.refresh_teams();
    wait_teams(&b, "Sean waiting", |s| {
        contact(s, sean_id).is_some_and(|c| matches!(c.status, ContactStatus::Unavailable { .. }))
    })
    .await;
    b.client.inner.teams.synced().await;
    assert!(b.client.pin(sean_id).unwrap().is_none());
    drop(hold);
    wait_teams(&b, "Sean pinned", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A pin stored meanwhile (a race with another path) is never replaced by
/// a first-use pin of another root: it is an identity change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_use_pin_never_replaces_another_root() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, _) = kim(&phoenix).await;
    let m = device_mallory();
    let other = crate::relay::device_log::VerifiedLog::verify(
        sean_id,
        &[add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac")],
    )
    .unwrap();
    b.client.inner.pins.pin_first(&other, false, None).unwrap();
    let real = a.client.own_pin().unwrap().unwrap().log().clone();
    let err = crate::relay::teams::pin_teammate(&b.client.inner, sean_id, &real, None).unwrap_err();
    assert!(
        matches!(err, RelayError::Trust(TrustError::IdentityChanged { .. })),
        "{err:?}"
    );
    assert_eq!(
        b.client.pin(sean_id).unwrap().unwrap().root(),
        m.public_identity().ed25519_public
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay lists a pinned teammate's real, active device as shared to a
/// team that teammate is not a member of. The device is not shown there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_device_listed_in_a_team_its_owner_is_not_in_is_hidden() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, _, team) = platform(&phoenix).await;
    let sean_dev = b64(&device_a().public_identity().ed25519_public);
    let forged = b64(&device_mallory().public_identity().ed25519_public);
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        for t in r["teams"].as_array_mut().unwrap() {
            let dev = if t["name"] == "Solo" {
                &sean_dev
            } else {
                // Also a device that is in no log of Sean's, in a team
                // Sean is in.
                &forged
            };
            t["shared_devices"]
                .as_array_mut()
                .unwrap()
                .push(json!({"account_id": sean_id.to_string(), "device_id": dev}));
        }
    }));
    let solo = b.client.create_team("Solo").await.unwrap();
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    let s = wait_teams(&b, "both teams, Sean's device in Platform", |s| {
        s.teams.len() == 2
            && s.teams
                .iter()
                .any(|t| t.team_id == team && t.devices.iter().any(|d| d.account_id == sean_id))
    })
    .await;
    let platform = s.teams.iter().find(|t| t.team_id == team).unwrap();
    assert_eq!(platform.devices.len(), 1, "{:?}", platform.devices);
    assert_eq!(
        platform.devices[0].device_id,
        device_a().public_identity().device_id()
    );
    let solo = s.teams.iter().find(|t| t.team_id == solo).unwrap();
    assert!(solo.devices.is_empty(), "{:?}", solo.devices);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A teammate's shared device can be asked for a session: the request
/// reaches it, and the host verifies the guest against the pin it took
/// through the team. A device that is not shared, a device of the own
/// account, and a teammate whose log the relay substituted are refused
/// before anything is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_teammate_s_shared_device_can_be_asked_for_a_session() {
    let phoenix = FakePhoenix::start().await;
    let (mut a, sean_id, b, kim_id, team) = platform(&phoenix).await;
    let sean_dev = device_a().public_identity().ed25519_public;
    let requests = |p: &FakePhoenix| {
        p.relay
            .lock()
            .pushes
            .iter()
            .filter(|(_, ev, _)| ev == "connect_request")
            .count()
    };

    let pending = b
        .client
        .send_contact_connect_request(sean_id, sean_dev, None)
        .await
        .unwrap();
    assert_eq!(pending.request.guest_account_id, kim_id);
    assert_eq!(pending.request.host_device_id, sean_dev);
    let RelayEvent::ConnectOffer(offer) =
        next_event(&mut a.events, |e| matches!(e, RelayEvent::ConnectOffer(_))).await
    else {
        unreachable!()
    };
    let verified = a.client.verify_offer(&offer).await.unwrap();
    assert!(!verified.own_account);
    assert_eq!(verified.request.guest_account_id, kim_id);
    let sent = requests(&phoenix);

    // The own account is not a contact, even with its device shared.
    b.client.share_device_with_team(team, true).await.unwrap();
    let err = b
        .client
        .send_contact_connect_request(kim_id, device_b().public_identity().ed25519_public, None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("a device of the own account is not a contact")
    );

    // No longer shared: refused, though Sean is pinned and the device active.
    a.client.share_device_with_team(team, false).await.unwrap();
    let err = b
        .client
        .send_contact_connect_request(sean_id, sean_dev, None)
        .await
        .unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("the device is not shared with a team of this account")
    );
    a.client.share_device_with_team(team, true).await.unwrap();

    // The relay lists a device as Sean's shared device that Sean's log
    // (unchanged, still extending the pin) does not have.
    let m = device_mallory();
    let forged = b64(&m.public_identity().ed25519_public);
    let sean_s = sean_id.to_string();
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        for t in r["teams"].as_array_mut().unwrap() {
            t["shared_devices"]
                .as_array_mut()
                .unwrap()
                .push(json!({"account_id": sean_s, "device_id": forged}));
        }
    }));
    let err = b
        .client
        .send_contact_connect_request(sean_id, m.public_identity().ed25519_public, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, RelayError::Trust(TrustError::DeviceNotActive { .. })),
        "{err:?}"
    );

    // Then it substitutes that key into Sean's log: neither it nor Sean's
    // real device is asked.
    let pinned = b.client.pin(sean_id).unwrap().unwrap();
    let mut served = pinned.log().entries().to_vec();
    served.push(add_record(
        sean_id,
        &m,
        &m,
        1,
        pinned.head().1,
        "Sean's laptop",
    ));
    phoenix.relay.lock().served_logs.insert(sean_id, served);
    for target in [m.public_identity().ed25519_public, sean_dev] {
        let err = b
            .client
            .send_contact_connect_request(sean_id, target, None)
            .await
            .unwrap_err();
        assert!(matches!(err, RelayError::Trust(_)), "{err:?}");
    }
    assert_eq!(requests(&phoenix), sent, "nothing was sent");
    assert_eq!(b.client.pin(sean_id).unwrap().unwrap(), pinned, "pin kept");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Asking a teammate's device refreshes the pin from the relay's log and
/// keeps the advanced pin, so a device the teammate just added is known
/// to the session code that reads the pin next.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_contact_connect_advances_the_stored_pin() {
    let phoenix = FakePhoenix::start().await;
    let (_a, sean_id, b, _, _) = platform(&phoenix).await;
    let pinned = b.client.pin(sean_id).unwrap().unwrap();
    let c = device_c();
    let added = add_record(
        sean_id,
        &device_a(),
        &c,
        1,
        pinned.head().1,
        "Sean's server",
    );
    let mut served = pinned.log().entries().to_vec();
    served.push(added.clone());
    let c_id = c.public_identity().ed25519_public;
    {
        let mut st = phoenix.relay.lock();
        st.served_logs.insert(sean_id, served);
        let head = json!({"seq": 1, "hash": b64(&added.hash())});
        let (sean_s, c_b64) = (sean_id.to_string(), b64(&c_id));
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            for t in r["teams"].as_array_mut().unwrap() {
                for m in t["members"].as_array_mut().unwrap() {
                    if m["account_id"] == json!(sean_s) {
                        m["head"] = head.clone();
                    }
                }
                t["shared_devices"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"account_id": sean_s, "device_id": c_b64}));
            }
        }));
    }
    // The device has no socket in the fake relay: the request itself is
    // refused there, after the client's checks passed.
    let err = b
        .client
        .send_contact_connect_request(sean_id, c_id, None)
        .await
        .unwrap_err();
    assert!(matches!(err, RelayError::Remote(_)), "{err:?}");
    let pin = b.client.pin(sean_id).unwrap().unwrap();
    assert_eq!(pin.head().0, 1);
    assert!(pin.require_active(&c_id).is_ok());
}

/// A link for another relay is refused before anything is sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_for_another_relay_is_refused_before_redeeming() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, _) = kim(&phoenix).await;
    let fp = fingerprint_digits(&device_a().public_identity().fingerprint);
    let link = InviteLink::parse(&format!(
        "https://relay.example.com/i/{}#v=2&k={}&fp={fp}&a={}&t={}",
        Uuid::new_v4(),
        b64(&[7; 32]),
        Uuid::new_v4(),
        Uuid::new_v4()
    ))
    .unwrap();
    let before = phoenix.relay.lock().pushes.len();
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert_eq!(
        err,
        RelayError::Mismatch("team invite link is for another relay")
    );
    let pushes = phoenix.relay.lock().pushes[before..].to_vec();
    assert!(
        !pushes.iter().any(|(_, ev, _)| ev == "team_invite_redeem"),
        "nothing redeemed"
    );
    b.client.shutdown().await;
}

/// Acceptance (§6.7, §17.2): the relay serves a pinned teammate's log with
/// a key that no active device of theirs signed, and claims that device is
/// shared with the team. The teammate becomes a typed refusal, the pin is
/// unchanged, and the device never appears.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn teammate_key_substitution_by_the_relay_is_refused() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, team) = platform(&phoenix).await;
    // Kim shares a real device first.
    b.client.share_device_with_team(team, true).await.unwrap();
    wait_teams(&a, "Kim pinned, device shown", |s| {
        contact(s, kim_id).is_some_and(|c| c.status == ContactStatus::Pinned)
            && s.teams[0].devices.iter().any(|d| d.account_id == kim_id)
    })
    .await;
    let pinned = a.client.pin(kim_id).unwrap().unwrap();

    let m = device_mallory();
    let mp = m.public_identity();
    let mut served = pinned.log().entries().to_vec();
    served.push(add_record(
        kim_id,
        &m,
        &m,
        1,
        pinned.head().1,
        "Kim's laptop",
    ));
    {
        let mut st = phoenix.relay.lock();
        // Serve the substituted log, report its head, and list the
        // substituted device as shared by Kim.
        st.served_logs.insert(kim_id, served.clone());
        let head = json!({"seq": 1, "hash": b64(&served[1].hash())});
        let mallory = mp.device_id();
        let kim_s = kim_id.to_string();
        st.teams_fake.tamper_list = Some(Box::new(move |r| {
            for t in r["teams"].as_array_mut().unwrap() {
                for m in t["members"].as_array_mut().unwrap() {
                    if m["account_id"] == json!(kim_s) {
                        m["head"] = head.clone();
                    }
                }
                t["shared_devices"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"account_id": kim_s, "device_id": mallory}));
            }
        }));
    }
    a.client.refresh_teams();
    let s = wait_teams(&a, "Kim refused", |s| {
        contact(s, kim_id).is_some_and(|c| matches!(c.status, ContactStatus::Refused { .. }))
    })
    .await;
    let ContactStatus::Refused { code, .. } = &contact(&s, kim_id).unwrap().status else {
        unreachable!()
    };
    assert_eq!(code, "device_log_invalid");
    assert!(
        s.teams[0]
            .devices
            .iter()
            .all(|d| d.device_id != mp.device_id()),
        "the substituted device is never shown"
    );
    assert!(
        s.teams[0].devices.iter().all(|d| d.account_id != kim_id),
        "no device of a refused teammate is shown: {s:#?}"
    );
    assert_eq!(
        a.client.pin(kim_id).unwrap().unwrap(),
        pinned,
        "the pin is unchanged"
    );
    // The same check through the account API names the rule.
    assert_eq!(
        a.client.check_account(kim_id).await.unwrap_err(),
        RelayError::Trust(TrustError::Invalid(LogError::SignerNotActive {
            seq: 1,
            signer: mp.ed25519_public
        }))
    );
    let _ = (sean_id, team);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay rewrites a pinned teammate's root (substitution or a
/// recovery): with a multi-entry pin the fetch from the pinned head looks
/// like a rollback (#1149), and the client still reports it as an
/// identity change with both fingerprints. Only an explicit
/// re-verification with the new fingerprint replaces the pin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rewritten_teammate_root_is_an_identity_change() {
    let phoenix = FakePhoenix::start().await;
    let (a, _, b, kim_id, _) = platform(&phoenix).await;
    // Kim adds a second device, so Sean's pin has two entries.
    let kim_log = b.client.own_pin().unwrap().unwrap();
    let c = device_c();
    let e1 = add_record(kim_id, &device_b(), &c, 1, kim_log.head().1, "Kim's iPad");
    phoenix
        .relay
        .lock()
        .accounts
        .get_mut(&kim_id)
        .unwrap()
        .1
        .push(e1);
    a.client.refresh_teams();
    a.client.inner.teams.synced().await;
    assert_eq!(a.client.pin(kim_id).unwrap().unwrap().head().0, 1);
    let pinned = a.client.pin(kim_id).unwrap().unwrap();

    let m = device_mallory();
    let root = add_record(kim_id, &m, &m, 0, [0; 32], "Kim's Mac");
    // The relay serves the new root and reports its head.
    phoenix
        .relay
        .lock()
        .served_logs
        .insert(kim_id, vec![root.clone()]);
    report_head(&phoenix, kim_id, &root);
    a.client.refresh_teams();
    let s = wait_teams(&a, "Kim's identity change", |s| {
        contact(s, kim_id)
            .is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
    })
    .await;
    let ContactStatus::IdentityChanged {
        pinned_fingerprint,
        new_fingerprint,
    } = contact(&s, kim_id).unwrap().status.clone()
    else {
        unreachable!()
    };
    assert_eq!(pinned_fingerprint, device_b().public_identity().fingerprint);
    assert_eq!(new_fingerprint, m.public_identity().fingerprint);
    assert_eq!(a.client.pin(kim_id).unwrap().unwrap(), pinned);

    // Re-verification must name the fingerprint the relay serves now.
    assert!(
        a.client
            .reverify_contact(kim_id, &pinned_fingerprint)
            .await
            .is_err()
    );
    assert_eq!(a.client.pin(kim_id).unwrap().unwrap(), pinned);
    let pin = a
        .client
        .reverify_contact(kim_id, &new_fingerprint)
        .await
        .unwrap();
    assert_eq!(pin.root(), m.public_identity().ed25519_public);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A pin outlives the membership: a teammate who leaves and comes back
/// with another root is refused as an identity change, never pinned again
/// on first use.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_teammate_who_returns_with_another_key_is_not_pinned_again() {
    let phoenix = FakePhoenix::start().await;
    let (a, _, b, kim_id, team) = platform(&phoenix).await;
    b.client.leave_team(team).await.unwrap();
    wait_teams(&a, "Kim gone", |s| contact(s, kim_id).is_none()).await;
    let kim_root = device_b().public_identity().ed25519_public;
    let pinned = |a: &Device| a.client.pin(kim_id).unwrap().map(|p| p.root());
    assert_eq!(pinned(&a), Some(kim_root), "the pin is kept");

    // The relay brings "Kim" back with its own root.
    let m = device_mallory();
    let root = add_record(kim_id, &m, &m, 0, [0; 32], "Kim's Mac");
    report_head(&phoenix, kim_id, &root);
    {
        let mut st = phoenix.relay.lock();
        st.served_logs.insert(kim_id, vec![root]);
        st.teams_fake
            .teams
            .get_mut(&team)
            .unwrap()
            .members
            .push(kim_id);
    }
    a.client.refresh_teams();
    let s = wait_teams(&a, "Kim back with an identity change", |s| {
        contact(s, kim_id)
            .is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
    })
    .await;
    assert!(
        s.teams[0].devices.iter().all(|d| d.account_id != kim_id),
        "{s:#?}"
    );
    assert_eq!(pinned(&a), Some(kim_root), "not re-pinned");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Acceptance: removal stops presence. The removed member's team, its
/// presence and the topic go at once, and a relay that keeps sending
/// presence for the team afterwards is ignored. On the owner's side, the
/// removed member's device is gone even while the relay still sends its
/// presence.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removal_stops_team_presence() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, team) = platform(&phoenix).await;
    b.client.share_device_with_team(team, true).await.unwrap();
    let kim_dev = device_b().public_identity().device_id();
    let sean_dev = device_a().public_identity().device_id();
    wait_teams(&a, "Kim's device online", |s| {
        s.teams.iter().any(|t| {
            t.devices
                .iter()
                .any(|d| d.device_id == kim_dev && d.online.is_some())
        })
    })
    .await;
    wait_teams(&b, "Sean's device online", |s| {
        s.teams.iter().any(|t| {
            t.devices
                .iter()
                .any(|d| d.device_id == sean_dev && d.online.is_some())
        })
    })
    .await;

    a.client.remove_team_member(team, kim_id).await.unwrap();
    wait_teams(&b, "the team gone for Kim", |s| s.teams.is_empty()).await;
    wait_teams(&a, "Kim's device gone", |s| {
        s.teams[0].devices.iter().all(|d| d.device_id != kim_dev) && contact(s, kim_id).is_none()
    })
    .await;

    // A misbehaving relay keeps sending presence on both sides.
    let topic = format!("team:{team}");
    let diff = |dev: &str, acct: Uuid| {
        json!([null, null, topic, "presence_diff",
               {"joins": {dev: {"metas": [{"phx_ref": "late", "device_id": dev,
                 "account_id": acct.to_string(), "online_at": 2, "connectable": true}]}},
                "leaves": {}}])
    };
    assert!(phoenix.send_raw(
        &device_b().public_identity().ed25519_public,
        diff(&sean_dev, sean_id)
    ));
    assert!(phoenix.send_raw(
        &device_a().public_identity().ed25519_public,
        diff(&kim_dev, kim_id)
    ));
    // A sync asked for now reads its `team_list` reply after those frames
    // on the same socket.
    for d in [&a, &b] {
        d.client.refresh_teams();
        d.client.inner.teams.synced().await;
    }
    let s = b.client.teams_snapshot();
    assert!(s.teams.is_empty(), "{s:#?}");
    let s = a.client.teams_snapshot();
    assert!(
        s.teams[0].devices.iter().all(|d| d.device_id != kim_dev),
        "{s:#?}"
    );
    // Kim's team topic was closed and is not rejoined.
    // Kim's joins only: Sean's own join may land at any time.
    let kim_key = device_b().public_identity().ed25519_public;
    let joins = |p: &FakePhoenix| {
        p.relay
            .lock()
            .joins_by
            .iter()
            .filter(|(t, d)| *t == topic && *d == kim_key)
            .count()
    };
    let before = joins(&phoenix);
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    assert_eq!(joins(&phoenix), before);
    // Kim cannot share into the team any more.
    assert!(b.client.share_device_with_team(team, true).await.is_err());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// `phx_close` on a team topic is final while the team is still listed:
/// the client drops its presence and does not rejoin (#1166).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_team_topic_is_not_rejoined_while_listed() {
    let phoenix = FakePhoenix::start().await;
    let (a, _, b, _, team) = platform(&phoenix).await;
    let topic = format!("team:{team}");
    wait_teams(&b, "joined", |s| {
        s.teams
            .first()
            .is_some_and(|t| t.presence == TeamPresence::Joined)
    })
    .await;
    // Kim's joins only: Sean's own join may land at any time.
    let kim_key = device_b().public_identity().ed25519_public;
    let joins = |p: &FakePhoenix| {
        p.relay
            .lock()
            .joins_by
            .iter()
            .filter(|(t, d)| *t == topic && *d == kim_key)
            .count()
    };
    let before = joins(&phoenix);
    assert!(phoenix.send_raw(
        &device_b().public_identity().ed25519_public,
        json!([null, null, topic, "phx_close", {}])
    ));
    let s = wait_teams(&b, "presence dropped", |s| {
        s.teams.first().is_some_and(|t| {
            t.presence == TeamPresence::Joining && t.devices.iter().all(|d| d.online.is_none())
        })
    })
    .await;
    assert_eq!(s.teams.len(), 1, "still listed");
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    assert_eq!(joins(&phoenix), before, "not rejoined");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// After a reconnect the client re-reads `team_list` (a targeted invite
/// whose push it missed shows up) and its team topics are joined again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnect_rereads_the_team_list_and_rejoins() {
    let phoenix = FakePhoenix::start().await;
    let (a, _, b, kim_id, team) = platform(&phoenix).await;
    let topic = format!("team:{team}");
    let kim_dev = device_b().public_identity().ed25519_public;
    // Kim's joins only: Sean's own join may land at any time.
    let kim_key = device_b().public_identity().ed25519_public;
    let joins = |p: &FakePhoenix| {
        p.relay
            .lock()
            .joins_by
            .iter()
            .filter(|(t, d)| *t == topic && *d == kim_key)
            .count()
    };
    wait_until(|| joins(&phoenix) >= 1).await;
    let j0 = joins(&phoenix);
    // Kim misses the `team_invited` push (pushes are not replayed, §7.3),
    // and a sync already in flight must not see the invite either, so the
    // relay hides invites until the connection drops.
    {
        let mut st = phoenix.relay.lock();
        st.socket_accounts.remove(&kim_dev);
        st.teams_fake.tamper_list = Some(Box::new(|r| r["invites"] = json!([])));
    }
    let second = a.client.create_team("Infra").await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(second, kim_id, Some(Role::Operator))
        .await
        .unwrap();
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    assert!(b.client.teams_snapshot().invites.is_empty());

    phoenix.relay.lock().teams_fake.tamper_list = None;
    phoenix.drop_all();
    let s = wait_teams(&b, "the missed invite", |s| {
        s.invites.iter().any(|i| i.invite_id == invite.invite_id)
    })
    .await;
    assert_eq!(s.invites[0].name, "Infra");
    wait_until(|| joins(&phoenix) > j0).await;
    wait_teams(&b, "rejoined", |s| {
        s.teams
            .iter()
            .any(|t| t.team_id == team && t.presence == TeamPresence::Joined)
    })
    .await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A targeted invite: the target sees it, and accepting pins the inviter
/// on first use (§6.7: no link fingerprint vouches for it, so it is not
/// reported as verified), with its fingerprint to compare. Declining works
/// for the target only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn targeted_invite_accept_and_decline() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (mut b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(team, kim_id, Some(Role::Approver))
        .await
        .unwrap();
    assert!(invite.url.is_none());
    next_event(
        &mut b.events,
        |e| matches!(e, RelayEvent::Team(TeamEvent::Invited(i)) if i.invite_id == invite.invite_id),
    )
    .await;
    wait_teams(&b, "the invite", |s| {
        s.invites.iter().any(|i| i.invite_id == invite.invite_id)
    })
    .await;

    let joined = b.client.accept_team_invite(invite.invite_id).await.unwrap();
    assert!(!joined.inviter_verified);
    assert_eq!(joined.inviter_account_id, sean_id);
    assert_eq!(
        b.client.pin(sean_id).unwrap().map(|p| p.root()),
        Some(device_a().public_identity().ed25519_public)
    );
    let s = wait_teams(&b, "Sean pinned", |s| {
        contact(s, sean_id).is_some_and(|c| c.status == ContactStatus::Pinned)
    })
    .await;
    let fp = contact(&s, sean_id).unwrap().fingerprint.clone().unwrap();
    assert_eq!(fp, joined.inviter_fingerprint);
    assert!(b.client.contact_fingerprint_matches(sean_id, &fp).unwrap());
    assert!(
        !b.client
            .contact_fingerprint_matches(sean_id, &device_mallory().public_identity().fingerprint)
            .unwrap()
    );

    // Sean sees Kim with the proposed role.
    let s = wait_teams(&a, "Kim", |s| contact(s, kim_id).is_some()).await;
    assert_eq!(
        contact(&s, kim_id).unwrap().proposed_role,
        Some(Role::Approver)
    );

    // A second invite, declined.
    let other = a.client.create_team("Infra").await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(other, kim_id, None)
        .await
        .unwrap();
    wait_teams(&b, "the second invite", |s| {
        s.invites.iter().any(|i| i.invite_id == invite.invite_id)
    })
    .await;
    b.client
        .decline_team_invite(invite.invite_id)
        .await
        .unwrap();
    wait_teams(&b, "no invites", |s| s.invites.is_empty()).await;
    assert!(b.client.accept_team_invite(invite.invite_id).await.is_err());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Trust on first use binds the log that was checked: once a targeted
/// inviter is pinned, a log the relay swaps in afterwards is an identity
/// change, and the pin stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_log_swapped_after_a_first_use_pin_is_an_identity_change() {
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
    let joined = b.client.accept_team_invite(invite.invite_id).await.unwrap();
    let sean_root = device_a().public_identity().ed25519_public;
    assert_eq!(
        b.client.pin(sean_id).unwrap().map(|p| p.root()),
        Some(sean_root)
    );

    let m = device_mallory();
    let root = add_record(sean_id, &m, &m, 0, [0; 32], "Sean's Mac");
    report_head(&phoenix, sean_id, &root);
    phoenix.relay.lock().served_logs.insert(sean_id, vec![root]);
    b.client.refresh_teams();
    let s = wait_teams(&b, "the swapped log refused", |s| {
        contact(s, sean_id)
            .is_some_and(|c| matches!(c.status, ContactStatus::IdentityChanged { .. }))
    })
    .await;
    assert_eq!(
        contact(&s, sean_id).unwrap().fingerprint.as_deref(),
        Some(joined.inviter_fingerprint.as_str())
    );
    assert_eq!(
        b.client.pin(sean_id).unwrap().map(|p| p.root()),
        Some(sean_root),
        "the pin stays"
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// With teams off at the relay nothing is attempted and the snapshot says
/// teams are unavailable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn teams_off_at_the_relay() {
    let phoenix = FakePhoenix::start().await;
    let (a, _) = sean(&phoenix).await;
    let err = a.client.create_team("Platform").await.unwrap_err();
    assert_eq!(err, RelayError::FeatureDisabled("teams"));
    a.client.refresh_teams();
    a.client.inner.teams.synced().await;
    assert!(!a.client.teams_snapshot().available);
    assert!(
        !phoenix
            .relay
            .lock()
            .pushes
            .iter()
            .any(|(_, e, _)| e.starts_with("team_")),
        "no team event is sent"
    );
    a.client.shutdown().await;
}

/// Collects formatted tracing output, for the test below.
#[derive(Clone, Default)]
pub(super) struct Captured(pub(super) std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Captured {
    type Writer = Captured;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// The link secret appears only in the returned URL: not in the tracing
/// output (every level, captured while invites are created, redeemed and
/// refused), not in `Debug` of the invite or the parsed link, not in the
/// teams snapshot, and not in what the client sent to the relay other
/// than the redeem itself. A current-thread runtime, so the subscriber
/// set for this thread sees the client's tasks too.
#[tokio::test(flavor = "current_thread")]
async fn the_invite_secret_stays_out_of_logs_and_state() {
    let logs = Captured::default();
    // With a single registered dispatcher, tracing-core rebuilds a new
    // callsite's interest from the default of whichever thread hits it
    // first, so a parallel test thread without a subscriber would disable
    // it for good. A second live dispatcher makes every rebuild consult
    // the registered ones, this capture included.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let phoenix = FakePhoenix::start().await;
    let (a, _, b, _, team) = platform(&phoenix).await;
    let invite = a.client.create_link_invite(team, None).await.unwrap();
    let url = invite.url.as_ref().unwrap().expose().to_string();
    let k = url
        .split("&k=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    assert!(!format!("{invite:?}").contains(&k));
    let link = InviteLink::parse(&url).unwrap();
    assert!(!format!("{link:?}").contains(&k));
    assert!(
        !serde_json::to_string(&a.client.teams_snapshot())
            .unwrap()
            .contains(&k)
    );
    let sent: Vec<String> = phoenix
        .relay
        .lock()
        .pushes
        .iter()
        .filter(|(_, e, _)| e == "team_invite_create")
        .map(|(_, _, p)| p.to_string())
        .collect();
    assert!(
        sent.iter().all(|p| !p.contains(&k)),
        "only the hash goes to the relay"
    );

    // A refused redeem logs a warning: the capture works, and that
    // warning has no secret either.
    // (Kim is already in the team: the relay refuses the redeem. A team
    // this account was already in is not quarantined.)
    let err = b.client.redeem_invite_link(&link).await.unwrap_err();
    assert!(!b.client.inner.pins.quarantined().unwrap().contains(&team));
    let out = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        out.contains("refused a redeemed team invite"),
        "{err:?}: {out}"
    );
    assert!(!out.contains(&k), "the secret is in the logs");
    let link_k = b64(link.secret());
    assert!(!out.contains(&link_k));
    a.client.shutdown().await;
    b.client.shutdown().await;
}
