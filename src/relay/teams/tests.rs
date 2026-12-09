//! Unit tests: invite links, tolerant wire parsing and role proposals.

use std::collections::HashMap;

use serde_json::json;
use uuid::Uuid;

use super::invite::InviteLink;
use super::wire::{LeaveReason, TeamEvent, TeamList};
use super::{Proposal, TeamsState, proposed_role};
use crate::relay::encoding::b64;
use crate::remote_access::Role;

const FP: &str = "805508403813966578202400048639";

fn link(fragment: &str) -> String {
    format!("https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004#{fragment}")
}

#[test]
fn an_invite_link_round_trips_and_hides_its_secret() {
    let k = b64(&[0xcc; 32]);
    let text = link(&format!("k={k}&fp={FP}"));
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
        link(&format!("k={k}")),
        // Fingerprint with spaces, too short, or not digits.
        link(&format!("k={k}&fp=80550 84038 13966 57820 24000 48639")),
        link(&format!("k={k}&fp=8055084038")),
        link(&format!("k={k}&fp=80550840381396657820240004863x")),
        // No secret, a short secret, a repeated field.
        link(&format!("fp={FP}")),
        link(&format!("k={}&fp={FP}", b64(&[1; 16]))),
        link(&format!("k={k}&k={k}&fp={FP}")),
        // Wrong path, a query, a bad id, no fragment, not a URL.
        format!("https://relay.example.com/enrol#k={k}&fp={FP}"),
        format!(
            "https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004?x=1#k={k}&fp={FP}"
        ),
        format!("https://relay.example.com/i/not-a-uuid#k={k}&fp={FP}"),
        "https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004".to_string(),
        format!("relay.example.com/i/x#k={k}"),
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
