//! Unit tests: invite links, tolerant wire parsing and role proposals.

use std::collections::HashMap;

use serde_json::json;
use uuid::Uuid;

use super::invite::InviteLink;
use super::wire::{LeaveReason, TeamEvent, TeamList, team_topic};
use super::{Proposal, TeamsState, proposed_role};
use crate::relay::channels::ChannelEvent;
use crate::relay::encoding::{RelayOrigin, b64};
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::pins::PinStore;
use crate::remote_access::Role;

const FP: &str = "805508403813966578202400048639";
/// The inviter account and team of a link (`a`, `t`).
const AT: &str = "a=0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e&t=0190f5a6-0000-7000-8000-000000000001";

fn link(fragment: &str) -> String {
    format!("https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004#{fragment}")
}

#[test]
fn an_invite_link_round_trips_and_hides_its_secret() {
    let k = b64(&[0xcc; 32]);
    let text = link(&format!("v=2&k={k}&fp={FP}&{AT}"));
    let parsed = InviteLink::parse(&text).unwrap();
    assert_eq!(parsed.origin.as_str(), "https://relay.example.com");
    assert_eq!(
        parsed.invite_id,
        Uuid::parse_str("0190f5a6-0000-7000-8000-000000000004").unwrap()
    );
    assert_eq!(parsed.secret(), &[0xcc; 32]);
    assert_eq!(parsed.inviter_fingerprint, FP);
    assert_eq!(parsed.url().expose(), text);
    assert!(!format!("{parsed:?}").contains(&k));
    assert!(!format!("{:?}", parsed.url()).contains(&k));
    // Surrounding whitespace from a paste is fine.
    assert!(InviteLink::parse(&format!("  {text}\n")).is_ok());
}

#[test]
fn malformed_invite_links_are_refused_without_echoing_them() {
    let k = b64(&[0xcc; 32]);
    let bad = [
        // No fingerprint: never downgraded to an unverified first contact.
        link(&format!("v=2&k={k}&{AT}")),
        // Fingerprint with spaces, too short, or not digits.
        link(&format!(
            "v=2&k={k}&fp=80550 84038 13966 57820 24000 48639&{AT}"
        )),
        link(&format!("v=2&k={k}&fp=8055084038&{AT}")),
        link(&format!("v=2&k={k}&fp=80550840381396657820240004863x&{AT}")),
        // No secret, a short secret, a repeated field.
        link(&format!("v=2&fp={FP}&{AT}")),
        link(&format!("v=2&k={}&fp={FP}&{AT}", b64(&[1; 16]))),
        link(&format!("v=2&k={k}&k={k}&fp={FP}&{AT}")),
        // Wrong path, a query, a bad id, no fragment, not a URL.
        format!("https://relay.example.com/enrol#v=2&k={k}&fp={FP}&{AT}"),
        format!(
            "https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004?x=1#v=2&k={k}&fp={FP}&{AT}"
        ),
        format!("https://relay.example.com/i/not-a-uuid#v=2&k={k}&fp={FP}&{AT}"),
        "https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004".to_string(),
        format!("relay.example.com/i/x#v=2&k={k}"),
    ];
    for text in bad {
        let err = InviteLink::parse(&text).unwrap_err();
        assert!(!err.to_string().contains(&k), "{err}");
    }
}

#[test]
fn team_list_parses_the_additive_fields_and_tolerates_their_absence() {
    let a = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e";
    let t = "0190f5a6-0000-7000-8000-000000000001";
    let device = b64(&[3; 32]);
    let full = TeamList::parse(&json!({
        "teams": [{"team_id": t, "name": "Platform", "owner_account_id": a,
                   "members": [{"account_id": a, "display_name": "Sean", "head": null},
                               {"account_id": a, "display_name": "dup", "head": null}],
                   "shared_devices": [{"account_id": a, "device_id": device}]}],
        "invites": [{"invite_id": t, "team_id": t, "name": "Platform",
                     "inviter": {"account_id": a, "display_name": "Sean"}}],
    }))
    .unwrap();
    let team = &full.teams[0];
    assert_eq!(team.owner_account_id.unwrap().to_string(), a);
    assert_eq!(team.members.len(), 1, "a repeated member is listed once");
    assert_eq!(team.members[0].head, None);
    assert_eq!(team.shared_devices[0].device_id, [3; 32]);
    assert_eq!(full.invites.len(), 1);

    // A relay before #1166: no owner, no invites.
    let old = TeamList::parse(&json!({"teams": [{"team_id": t, "name": "P",
        "members": [{"account_id": a, "display_name": "Sean",
                     "head": {"seq": 0, "hash": "x"}}], "shared_devices": []}]}))
    .unwrap();
    assert_eq!(old.teams[0].owner_account_id, None);
    assert!(old.invites.is_empty());

    // Ids are never guessed.
    assert!(TeamList::parse(&json!({"teams": [{"team_id": "nope"}]})).is_err());
    assert!(
        TeamList::parse(&json!({"teams": [{"team_id": t,
        "shared_devices": [{"account_id": a, "device_id": "short"}]}]}))
        .is_err()
    );
}

#[test]
fn team_pushes_parse() {
    let a = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e";
    let t = "0190f5a6-0000-7000-8000-000000000001";
    let left = TeamEvent::parse(
        "team_member_left",
        &json!({"team_id": t, "account_id": a, "reason": "removed", "owner_account_id": null}),
    )
    .unwrap()
    .unwrap();
    assert!(matches!(
        left,
        TeamEvent::MemberLeft {
            reason: LeaveReason::Removed,
            owner_account_id: None,
            ..
        }
    ));
    // §12.2's original payload, without the additive fields.
    let old = TeamEvent::parse("team_member_left", &json!({"team_id": t, "account_id": a}))
        .unwrap()
        .unwrap();
    assert!(matches!(
        old,
        TeamEvent::MemberLeft {
            reason: LeaveReason::Other,
            ..
        }
    ));
    let joined = TeamEvent::parse(
        "team_member_joined",
        &json!({"team_id": t, "account_id": a, "display_name": "Kim", "head": null}),
    )
    .unwrap()
    .unwrap();
    assert!(matches!(joined, TeamEvent::MemberJoined { head: None, .. }));
    assert_eq!(
        TeamEvent::parse("team_renamed", &json!({"team_id": t, "name": "X"}))
            .unwrap()
            .unwrap()
            .team_id()
            .to_string(),
        t
    );
    assert_eq!(
        TeamEvent::parse("team_something_new", &json!({})).unwrap(),
        None
    );
    assert!(TeamEvent::parse("team_renamed", &json!({"team_id": "x"})).is_err());
}

#[test]
fn a_targeted_proposal_is_used_up_and_links_give_the_lowest_role() {
    let team = Uuid::new_v4();
    let kim = Uuid::new_v4();
    let lee = Uuid::new_v4();
    let mut p = HashMap::new();
    let prop = |target, role, expires_at| Proposal {
        team_id: team,
        target,
        role,
        expires_at,
    };
    p.insert(Uuid::new_v4(), prop(Some(kim), Role::Operator, 100));
    p.insert(Uuid::new_v4(), prop(None, Role::Collaborator, 100));
    p.insert(Uuid::new_v4(), prop(None, Role::Viewer, 100));
    p.insert(Uuid::new_v4(), prop(None, Role::Owner, 5));
    assert_eq!(proposed_role(&mut p, team, kim, 10), Some(Role::Operator));
    // Kim's targeted proposal is spent; the expired Owner link is gone.
    assert_eq!(p.len(), 2);
    assert_eq!(proposed_role(&mut p, team, kim, 10), Some(Role::Viewer));
    assert_eq!(proposed_role(&mut p, team, lee, 10), Some(Role::Viewer));
    assert_eq!(proposed_role(&mut p, Uuid::new_v4(), lee, 10), None);
    assert_eq!(proposed_role(&mut p, team, lee, 1000), None, "expired");
}

/// A state listing one joined team of `own` and `kim`, with presence.
fn joined_state(own: Uuid, kim: Uuid, team: Uuid) -> TeamsState {
    let ts = TeamsState::new();
    {
        let mut st = ts.lock();
        st.own = Some(own);
        st.list = TeamList::parse(&json!({"teams": [{"team_id": team.to_string(),
            "name": "Platform", "owner_account_id": kim.to_string(),
            "members": [{"account_id": own.to_string(), "display_name": "Sean", "head": null},
                        {"account_id": kim.to_string(), "display_name": "Kim", "head": null}],
            "shared_devices": []}]}))
        .unwrap();
        st.joined.insert(team);
        st.live.insert(team);
        st.presence.entry(team).or_default();
    }
    ts
}

/// Being removed drops the team and its presence at once, before the
/// relay's `phx_close` or the next `team_list` arrives.
#[test]
fn the_own_member_left_push_drops_the_team_at_once() {
    let (own, kim, team) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let ts = joined_state(own, kim, team);
    ts.apply_event(
        &TeamEvent::MemberLeft {
            team_id: team,
            account_id: own,
            reason: LeaveReason::Removed,
            owner_account_id: Some(kim),
        },
        own,
    );
    let st = ts.lock();
    assert!(st.list.teams.is_empty());
    assert!(!st.presence.contains_key(&team));
    assert!(!st.live.contains(&team));
}

/// The refusal of a rejoin can be observed after a sync already saw the
/// account out of the team: it is not recorded, or an invite back would
/// find the join refused (#1374). For a listed team it is, and an own
/// `team_member_left` ends it.
#[test]
fn a_refused_join_is_kept_only_while_the_team_is_listed() {
    let (own, kim, team) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let refused = ChannelEvent::JoinFailed {
        topic: team_topic(team),
        error: crate::relay::error::RemoteError {
            status: None,
            code: ErrorCode::UnauthorizedTopic,
            message: String::new(),
            retry_after: None,
        },
    };
    let ts = joined_state(own, kim, team);
    ts.observe(&refused, "device:x", own);
    assert!(ts.lock().join_refused.contains_key(&team));
    ts.apply_event(
        &TeamEvent::MemberLeft {
            team_id: team,
            account_id: own,
            reason: LeaveReason::Removed,
            owner_account_id: Some(kim),
        },
        own,
    );
    assert!(ts.lock().join_refused.is_empty());
    ts.observe(&refused, "device:x", own);
    assert!(ts.lock().join_refused.is_empty(), "no longer listed");
}

/// Leaving a team ends a refused join of it, so that an invite straight
/// back joins the topic.
#[test]
fn leaving_a_team_ends_a_refused_join() {
    let (own, kim, team) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let dir = tempfile::tempdir().unwrap();
    let origin = RelayOrigin::parse("https://relay.example.com").unwrap();
    let pins = PinStore::new(dir.path().join("claudette.db"), origin);
    let ts = joined_state(own, kim, team);
    let code = "unauthorized_topic".to_string();
    ts.lock().join_refused.insert(team, code);
    let leave = ts.leave_sent(&pins, team);
    ts.forget_left_team(&pins, leave).unwrap();
    assert!(ts.lock().join_refused.is_empty());
}

/// A late presence frame for a team that is no longer listed, or whose
/// topic is no longer joined, is dropped rather than tracked.
#[test]
fn presence_for_a_team_that_is_gone_is_dropped() {
    let (own, kim, team) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let frame = json!({b64(&[9; 32]): {"metas": [{"account_id": kim.to_string()}]}});

    let ts = joined_state(own, kim, team);
    ts.lock().list.teams.clear();
    ts.lock().presence.clear();
    ts.on_presence(team, "presence_state", &frame);
    assert!(ts.lock().presence.is_empty(), "not listed");

    let ts = joined_state(own, kim, team);
    ts.lock().joined.clear();
    ts.lock().presence.clear();
    ts.on_presence(team, "presence_state", &frame);
    assert!(ts.lock().presence.is_empty(), "not joined");
}

#[test]
fn a_link_names_the_inviter_and_team() {
    let k = b64(&[0xcc; 32]);
    let a = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e";
    let t = "0190f5a6-0000-7000-8000-000000000001";
    let text = link(&format!("v=2&k={k}&fp={FP}&a={a}&t={t}"));
    let parsed = InviteLink::parse(&text).unwrap();
    assert_eq!(parsed.inviter_account_id, Uuid::parse_str(a).unwrap());
    assert_eq!(parsed.team_id, Uuid::parse_str(t).unwrap());
    assert_eq!(parsed.url().expose(), text);
}

/// D72: version 2 is the only link format. A version 1 link (no `v`),
/// another version, or a link without `a` or `t` is malformed.
#[test]
fn a_version_1_link_is_refused() {
    let k = b64(&[0xcc; 32]);
    let a = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e";
    let t = "0190f5a6-0000-7000-8000-000000000001";
    for bad in [
        format!("k={k}&fp={FP}"),
        format!("k={k}&fp={FP}&a={a}&t={t}"),
        format!("v=1&k={k}&fp={FP}&a={a}&t={t}"),
        format!("v=3&k={k}&fp={FP}&a={a}&t={t}"),
        format!("v=2&k={k}&fp={FP}&t={t}"),
        format!("v=2&k={k}&fp={FP}&a={a}"),
        format!("v=2&k={k}&fp={FP}&a=nope&t={t}"),
        format!("v=2&k={k}&fp={FP}&a={a}&t=nope"),
    ] {
        let err = InviteLink::parse(&link(&bad)).unwrap_err();
        assert!(matches!(err, RelayError::Protocol(_)), "{bad}: {err:?}");
        assert!(!err.to_string().contains(&k), "{err}");
    }
}

/// #1227 P3: the client refuses an expired invite itself, in both checks,
/// once `expires_at` plus the clock skew allowance has passed.
#[test]
fn an_expired_invite_is_refused_by_the_client() {
    use sha2::{Digest, Sha256};

    use super::invite::{RedeemReply, Redeemed, check_inviter, check_redeemed_record};
    use super::wire::Inviter;
    use crate::relay::device_log::{DeviceKind, DeviceRecord, RecordBody, VerifiedLog};
    use crate::relay::encoding::CLOCK_SKEW_MS;
    use crate::relay::layouts::{InviteAudience, TeamInviteRecord};
    use crate::relay::tests::{T0, account, device_a, origin};

    let a = device_a();
    let p = a.public_identity();
    let root = DeviceRecord {
        account_id: account(),
        seq: 0,
        prev_hash: [0; 32],
        created_at: T0,
        signer: p.ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Desktop,
            name: "Sean's Mac".into(),
        },
    }
    .sign(&a);
    let log = VerifiedLog::verify(account(), &[root]).unwrap();
    let team = Uuid::parse_str("0190f5a6-0000-7000-8000-000000000001").unwrap();
    let link = InviteLink::parse(&link(&format!(
        "v=2&k={}&fp={}&a={}&t={team}",
        b64(&[0xcc; 32]),
        crate::relay::device_log::fingerprint_digits(&log.account_fingerprint()),
        account(),
    )))
    .unwrap();
    let expires_at = T0 + 1_000;
    let rec = TeamInviteRecord {
        relay_origin: origin().as_str().to_string(),
        invite_id: link.invite_id,
        team_id: team,
        inviter_account_id: account(),
        inviter_device_id: p.ed25519_public,
        audience: InviteAudience::Link {
            secret_hash: Sha256::digest([0xcc; 32]).into(),
        },
        expires_at,
    };
    let record = rec.to_bytes();
    let reply = RedeemReply {
        team_id: team,
        name: "Platform".into(),
        signature: a.sign(&record),
        record,
        inviter: Inviter {
            account_id: account(),
            display_name: "Sean".into(),
        },
    };
    let how = Redeemed::Link(&link);
    let own = Uuid::new_v4();
    let fp = link.inviter_fingerprint.clone();
    let last_ok = expires_at + CLOCK_SKEW_MS;
    for now in [expires_at, last_ok] {
        check_redeemed_record(&reply, &how, &origin(), own, now).unwrap();
        check_inviter(&rec, &reply.record, &reply.signature, &log, Some(&fp), now).unwrap();
    }
    let expired = RelayError::Mismatch("team invite expired");
    assert_eq!(
        check_redeemed_record(&reply, &how, &origin(), own, last_ok + 1).unwrap_err(),
        expired
    );
    assert_eq!(
        check_inviter(
            &rec,
            &reply.record,
            &reply.signature,
            &log,
            Some(&fp),
            last_ok + 1
        )
        .unwrap_err(),
        expired
    );
}

/// A sync pins on first use only if no redeem ran at any point since it
/// started, even one that already ended.
#[test]
fn a_redeem_during_a_sync_withholds_first_use_pins() {
    let teams = std::sync::Arc::new(TeamsState::new());
    let token = teams.first_use_token();
    assert!(teams.may_pin_since(token));
    let hold = teams.begin_redeem();
    assert_eq!(teams.first_use_token(), None, "none while a redeem runs");
    assert!(!teams.may_pin_since(token));
    drop(hold);
    assert!(!teams.may_pin_since(token), "a redeem ran meanwhile");
    let later = teams.first_use_token();
    assert!(later.is_some() && teams.may_pin_since(later));
}
