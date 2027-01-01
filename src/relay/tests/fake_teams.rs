//! The fake relay's teams (§12 and #1166): enough of `teams.ex` and
//! `team_channel.ex` to drive the client, plus hooks for a malicious relay
//! (tampering with `team_list` and redeem replies).

use std::collections::HashSet;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::fake::{Authed, FakeState};
use crate::relay::encoding::{b64, b64_decode, b64_decode_fixed};
use crate::relay::layouts::{InviteAudience, TeamInviteRecord, verify_device_signature};

#[derive(Debug, Clone)]
pub struct FakeTeam {
    pub name: String,
    pub owner: Uuid,
    /// In joining order.
    pub members: Vec<Uuid>,
    pub shared: Vec<(Uuid, [u8; 32])>,
}

#[derive(Debug, Clone)]
pub struct FakeInvite {
    pub team: Uuid,
    pub inviter: Uuid,
    pub record: Vec<u8>,
    pub signature: [u8; 64],
    pub target: Option<Uuid>,
    pub secret_hash: Option<[u8; 32]>,
    pub used: bool,
    pub declined: bool,
}

/// A hook that rewrites a reply before it is sent.
pub type Tamper = Box<dyn Fn(&mut Value) + Send>;

#[derive(Default)]
pub struct TeamsFake {
    pub teams: std::collections::HashMap<Uuid, FakeTeam>,
    pub invites: std::collections::HashMap<Uuid, FakeInvite>,
    /// Devices whose socket joined `team:<id>`.
    pub joined: std::collections::HashMap<Uuid, HashSet<[u8; 32]>>,
    pub tamper_list: Option<Tamper>,
    pub tamper_redeem: Option<Tamper>,
    /// Apply `team_invite_redeem` but never answer it (a dropped reply).
    pub drop_redeem_reply: bool,
    /// Answer `team_create` with this id, creating nothing.
    pub create_answers: Option<Uuid>,
    /// Apply `team_create` but never answer it.
    pub drop_create_reply: bool,
    /// Refuse every `team_list` with this code.
    pub list_error: Option<&'static str>,
    /// Refuse every `team_invite_redeem` with this code, joining nothing.
    pub refuse_redeem: Option<&'static str>,
    /// Tell a member who leaves nothing: no `team_member_left` push and no
    /// `phx_close` of its team topic (a relay that only answers).
    pub silent_leave: bool,
    /// Refuse every `team_leave` as if the caller were not a member, and
    /// change nothing.
    pub deny_leave: bool,
    /// Refuse only the next `team_leave`, with this code.
    pub refuse_next_leave: Option<&'static str>,
}

fn frame(topic: &str, event: &str, payload: Value) -> Message {
    Message::Text(
        json!([null, null, topic, event, payload])
            .to_string()
            .into(),
    )
}

fn send_device(st: &FakeState, device: &[u8; 32], event: &str, payload: &Value) {
    if let Some(tx) = st.sockets.get(device) {
        let _ = tx.send(frame(
            &format!("device:{}", b64(device)),
            event,
            payload.clone(),
        ));
    }
}

/// Push `event` on `device:` to every connected device of `accounts`.
fn notify_accounts(st: &FakeState, accounts: &[Uuid], event: &str, payload: &Value) {
    for (dev, acct) in &st.socket_accounts {
        if accounts.contains(acct) {
            send_device(st, dev, event, payload);
        }
    }
}

fn meta(account: Uuid, device: &[u8; 32]) -> Value {
    json!({"metas": [{"phx_ref": format!("t-{}", b64(device)), "device_id": b64(device),
                      "account_id": account.to_string(), "online_at": 1, "connectable": true,
                      "app_version": null}]})
}

/// Send a team presence diff to every socket joined to the team.
fn team_diff(st: &FakeState, team: Uuid, joins: Value, leaves: Value) {
    let topic = format!("team:{team}");
    let joined = st.teams_fake.joined.get(&team).cloned().unwrap_or_default();
    for d in joined {
        if let Some(tx) = st.sockets.get(&d) {
            let _ = tx.send(frame(
                &topic,
                "presence_diff",
                json!({"joins": joins, "leaves": leaves}),
            ));
        }
    }
}

/// The team's presence: shared devices whose socket joined the topic.
fn presence_state(st: &FakeState, team: Uuid) -> Value {
    let t = &st.teams_fake.teams[&team];
    let joined = st.teams_fake.joined.get(&team).cloned().unwrap_or_default();
    let mut out = serde_json::Map::new();
    for (acct, dev) in &t.shared {
        if joined.contains(dev) {
            out.insert(b64(dev), meta(*acct, dev));
        }
    }
    Value::Object(out)
}

/// `phx_join` on `team:<id>`: `Ok(presence_state)` or an error code.
pub fn join(st: &mut FakeState, me: &Authed, topic: &str) -> Result<Value, &'static str> {
    if !st.teams_enabled() {
        return Err("feature_disabled");
    }
    let team = Uuid::parse_str(topic.strip_prefix("team:").unwrap_or(""))
        .map_err(|_| "unauthorized_topic")?;
    let member = st
        .teams_fake
        .teams
        .get(&team)
        .is_some_and(|t| t.members.contains(&me.account));
    if !member {
        return Err("unauthorized_topic");
    }
    st.teams_fake
        .joined
        .entry(team)
        .or_default()
        .insert(me.device);
    let shared = st.teams_fake.teams[&team]
        .shared
        .contains(&(me.account, me.device));
    if shared {
        team_diff(
            st,
            team,
            json!({b64(&me.device): meta(me.account, &me.device)}),
            json!({}),
        );
    }
    Ok(presence_state(st, team))
}

/// The membership of `account` in `team` ended: drop its devices from
/// presence, close its team channels with `phx_close`, and tell everyone.
fn drop_member(st: &mut FakeState, team: Uuid, account: Uuid, reason: &str) {
    let Some(t) = st.teams_fake.teams.get_mut(&team) else {
        return;
    };
    t.members.retain(|m| *m != account);
    let gone: Vec<[u8; 32]> = t
        .shared
        .iter()
        .filter(|(a, _)| *a == account)
        .map(|(_, d)| *d)
        .collect();
    t.shared.retain(|(a, _)| *a != account);
    let owner = if t.owner == account {
        t.members.first().copied()
    } else {
        Some(t.owner)
    };
    if let Some(o) = owner {
        t.owner = o;
    }
    let remaining = t.members.clone();
    if remaining.is_empty() {
        st.teams_fake.teams.remove(&team);
    }
    let mut leaves = serde_json::Map::new();
    for d in &gone {
        leaves.insert(b64(d), meta(account, d));
    }
    // Close the former member's team channels.
    let topic = format!("team:{team}");
    let devices: Vec<[u8; 32]> = st
        .socket_accounts
        .iter()
        .filter(|(_, a)| **a == account)
        .map(|(d, _)| *d)
        .collect();
    for d in &devices {
        let was_joined = st
            .teams_fake
            .joined
            .get_mut(&team)
            .is_some_and(|j| j.remove(d));
        if was_joined
            && !st.teams_fake.silent_leave
            && let Some(tx) = st.sockets.get(d)
        {
            let _ = tx.send(frame(&topic, "phx_close", json!({})));
        }
    }
    if !gone.is_empty() {
        team_diff(st, team, json!({}), Value::Object(leaves));
    }
    let payload = json!({"team_id": team.to_string(), "account_id": account.to_string(),
                         "reason": reason, "owner_account_id": owner.map(|o| o.to_string())});
    let mut to = remaining;
    if !st.teams_fake.silent_leave {
        to.push(account);
    }
    notify_accounts(st, &to, "team_member_left", &payload);
}

fn head(st: &FakeState, account: Uuid) -> Value {
    st.accounts
        .get(&account)
        .and_then(|(_, log)| log.last())
        .map_or(
            Value::Null,
            |e| json!({"seq": e.seq, "hash": b64(&e.hash())}),
        )
}

fn member_of(st: &FakeState, team: &str, account: Uuid) -> Result<Uuid, &'static str> {
    let team = Uuid::parse_str(team).map_err(|_| "unauthorized")?;
    match st.teams_fake.teams.get(&team) {
        Some(t) if t.members.contains(&account) => Ok(team),
        _ => Err("unauthorized"),
    }
}

/// One `team_*` push.
pub fn handle(
    st: &mut FakeState,
    me: &Authed,
    event: &str,
    p: &Value,
) -> Result<Value, &'static str> {
    if !st.teams_enabled() {
        return Err("feature_disabled");
    }
    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match event {
        "team_create" => {
            let name = s("name");
            if name.is_empty() || name.len() > 64 {
                return Err("invalid_request");
            }
            if let Some(id) = st.teams_fake.create_answers {
                return Ok(json!({"team_id": id.to_string()}));
            }
            let id = Uuid::new_v4();
            st.teams_fake.teams.insert(
                id,
                FakeTeam {
                    name,
                    owner: me.account,
                    members: vec![me.account],
                    shared: Vec::new(),
                },
            );
            Ok(json!({"team_id": id.to_string()}))
        }
        "team_rename" => {
            let team = member_of(st, &s("team_id"), me.account)?;
            let t = st.teams_fake.teams.get_mut(&team).unwrap();
            if t.owner != me.account {
                return Err("unauthorized");
            }
            t.name = s("name");
            let members = t.members.clone();
            let payload = json!({"team_id": team.to_string(), "name": s("name")});
            notify_accounts(st, &members, "team_renamed", &payload);
            Ok(json!({}))
        }
        "team_leave" => {
            if let Some(code) = st.teams_fake.refuse_next_leave.take() {
                return Err(code);
            }
            if st.teams_fake.deny_leave {
                return Err("unauthorized");
            }
            let team = member_of(st, &s("team_id"), me.account)?;
            drop_member(st, team, me.account, "left");
            Ok(json!({}))
        }
        "team_remove_member" => {
            let team = member_of(st, &s("team_id"), me.account)?;
            let target = Uuid::parse_str(&s("account_id")).map_err(|_| "invalid_request")?;
            let t = &st.teams_fake.teams[&team];
            if t.owner != me.account || target == me.account {
                return Err("unauthorized");
            }
            if !t.members.contains(&target) {
                return Err("unauthorized");
            }
            drop_member(st, team, target, "removed");
            Ok(json!({}))
        }
        "team_share_device" => {
            let team = member_of(st, &s("team_id"), me.account)?;
            let shared = p
                .get("shared")
                .and_then(Value::as_bool)
                .ok_or("invalid_request")?;
            let joined = st
                .teams_fake
                .joined
                .get(&team)
                .is_some_and(|j| j.contains(&me.device));
            let t = st.teams_fake.teams.get_mut(&team).unwrap();
            let entry = (me.account, me.device);
            let was = t.shared.contains(&entry);
            if shared && !was {
                t.shared.push(entry);
                if joined {
                    team_diff(
                        st,
                        team,
                        json!({b64(&me.device): meta(me.account, &me.device)}),
                        json!({}),
                    );
                }
            } else if !shared && was {
                t.shared.retain(|e| *e != entry);
                if joined {
                    team_diff(
                        st,
                        team,
                        json!({}),
                        json!({b64(&me.device): meta(me.account, &me.device)}),
                    );
                }
            }
            Ok(json!({}))
        }
        "team_list" => {
            if let Some(code) = st.teams_fake.list_error {
                return Err(code);
            }
            let mut teams: Vec<(&Uuid, &FakeTeam)> = st
                .teams_fake
                .teams
                .iter()
                .filter(|(_, t)| t.members.contains(&me.account))
                .collect();
            teams.sort_by_key(|(id, _)| **id);
            let teams: Vec<Value> = teams
                .into_iter()
                .map(|(id, t)| {
                    json!({
                        "team_id": id.to_string(),
                        "name": t.name,
                        "owner_account_id": t.owner.to_string(),
                        "members": t.members.iter().map(|m| json!({
                            "account_id": m.to_string(),
                            "display_name": st.accounts.get(m).map(|a| a.0.clone()),
                            "head": head(st, *m),
                        })).collect::<Vec<_>>(),
                        "shared_devices": t.shared.iter().map(|(a, d)| json!({
                            "account_id": a.to_string(), "device_id": b64(d),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            let invites: Vec<Value> = st
                .teams_fake
                .invites
                .iter()
                .filter(|(_, i)| i.target == Some(me.account) && !i.used && !i.declined)
                .map(|(id, i)| pending(st, *id, i))
                .collect();
            let mut reply = json!({"teams": teams, "invites": invites});
            if let Some(t) = &st.teams_fake.tamper_list {
                t(&mut reply);
            }
            Ok(reply)
        }
        "team_invite_create" => {
            let team = member_of(st, &s("team_id"), me.account)?;
            let record = b64_decode("invite", &s("invite")).map_err(|_| "invalid_request")?;
            let sig = b64_decode_fixed::<64>("signature", &s("signature"))
                .map_err(|_| "invalid_request")?;
            let rec = TeamInviteRecord::parse(&record).map_err(|_| "invalid_request")?;
            if rec.team_id != team
                || rec.inviter_account_id != me.account
                || rec.inviter_device_id != me.device
            {
                return Err("invalid_request");
            }
            verify_device_signature(&me.device, &record, &sig).map_err(|_| "signature_invalid")?;
            let (target, secret_hash) = match rec.audience {
                InviteAudience::Account(a) => (Some(a), None),
                InviteAudience::Link { secret_hash } => (None, Some(secret_hash)),
            };
            let target_field = p.get("target_account_id").and_then(Value::as_str);
            if target.map(|t| t.to_string()).as_deref() != target_field {
                return Err("invalid_request");
            }
            let invite = FakeInvite {
                team,
                inviter: me.account,
                record,
                signature: sig,
                target,
                secret_hash,
                used: false,
                declined: false,
            };
            st.teams_fake.invites.insert(rec.invite_id, invite.clone());
            if let Some(t) = target {
                let payload = pending(st, rec.invite_id, &invite);
                notify_accounts(st, &[t], "team_invited", &payload);
            }
            Ok(json!({"invite_id": rec.invite_id.to_string()}))
        }
        "team_invite_redeem" => {
            if let Some(code) = st.teams_fake.refuse_redeem {
                return Err(code);
            }
            let id = Uuid::parse_str(&s("invite_id")).map_err(|_| "invalid_invite")?;
            let invite = st
                .teams_fake
                .invites
                .get(&id)
                .cloned()
                .ok_or("invalid_invite")?;
            let authorised = match (invite.secret_hash, p.get("secret").and_then(Value::as_str)) {
                (Some(hash), Some(secret)) => {
                    let secret =
                        b64_decode_fixed::<32>("secret", secret).map_err(|_| "invalid_invite")?;
                    <[u8; 32]>::from(Sha256::digest(secret)) == hash
                }
                (None, None) => invite.target == Some(me.account),
                _ => false,
            };
            if !authorised || invite.used || invite.declined {
                return Err("invalid_invite");
            }
            let t = st
                .teams_fake
                .teams
                .get_mut(&invite.team)
                .ok_or("invalid_invite")?;
            if t.members.contains(&me.account) {
                return Err("already_member");
            }
            t.members.push(me.account);
            let (name, members) = (t.name.clone(), t.members.clone());
            st.teams_fake.invites.get_mut(&id).unwrap().used = true;
            let joined = json!({"team_id": invite.team.to_string(), "account_id": me.account.to_string(),
                                "display_name": st.accounts.get(&me.account).map(|a| a.0.clone()),
                                "head": head(st, me.account)});
            notify_accounts(st, &members, "team_member_joined", &joined);
            let mut reply = json!({
                "team_id": invite.team.to_string(), "name": name,
                "invite": {"record": b64(&invite.record), "signature": b64(&invite.signature)},
                "inviter": {"account_id": invite.inviter.to_string(),
                            "display_name": st.accounts.get(&invite.inviter).map(|a| a.0.clone())},
            });
            if let Some(t) = &st.teams_fake.tamper_redeem {
                t(&mut reply);
            }
            Ok(reply)
        }
        "team_invite_decline" => {
            let id = Uuid::parse_str(&s("invite_id")).map_err(|_| "invalid_invite")?;
            match st.teams_fake.invites.get_mut(&id) {
                Some(i) if i.target == Some(me.account) && !i.used && !i.declined => {
                    i.declined = true;
                    Ok(json!({}))
                }
                _ => Err("invalid_invite"),
            }
        }
        _ => Err("invalid_request"),
    }
}

fn pending(st: &FakeState, id: Uuid, i: &FakeInvite) -> Value {
    json!({
        "invite_id": id.to_string(), "team_id": i.team.to_string(),
        "name": st.teams_fake.teams.get(&i.team).map(|t| t.name.clone()),
        "inviter": {"account_id": i.inviter.to_string(),
                    "display_name": st.accounts.get(&i.inviter).map(|a| a.0.clone())},
    })
}
