//! Leaving, being removed and coming back (#1374, left by the reviews of
//! #1366): a rejoin after a removal, a leave whose reply was lost, a sync
//! that ran into a failing redeem, and a second process on the same
//! database.

use serde_json::json;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::client::Device;
use super::fake::FakePhoenix;
use super::teams::{
    add_member, confirm, enable_teams, kim, know, platform, restart_kim, sean, wait_teams,
};
use super::teams_invites::{arrived, hold_reply};
use super::{device_a, device_b};
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::pins::PinStore;
use crate::relay::teams::{InviteLink, TeamPresence, TeamsSnapshot};

pub(super) fn lists(s: &TeamsSnapshot, team: Uuid) -> bool {
    s.teams.iter().any(|t| t.team_id == team)
}

fn in_topic(s: &TeamsSnapshot, team: Uuid) -> bool {
    s.teams
        .iter()
        .any(|t| t.team_id == team && t.presence == TeamPresence::Joined)
}

pub(super) fn known(d: &Device, team: Uuid) -> bool {
    d.client.inner.pins.known_teams().unwrap().contains(&team)
}

pub(super) fn quarantined(d: &Device, team: Uuid) -> bool {
    d.client.inner.pins.quarantined().unwrap().contains(&team)
}

/// How often a client left `team`'s topic by itself.
fn topic_leaves(p: &FakePhoenix, team: Uuid) -> usize {
    let topic = json!(format!("team:{team}"));
    let st = p.relay.lock();
    st.frames
        .iter()
        .filter(|f| f[2] == topic && f[3] == json!("phx_leave"))
        .count()
}

pub(super) async fn sync(d: &Device) {
    d.client.refresh_teams();
    d.client.inner.teams.synced().await;
}

/// Hide `team` from every `team_list` from now on.
pub(super) fn hide(p: &FakePhoenix, team: Uuid) {
    let hidden = json!(team.to_string());
    p.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        r["teams"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["team_id"] != hidden);
    }));
}

/// Make the relay garble every redeem reply, after applying the redeem.
pub(super) fn garble_redeems(p: &FakePhoenix) {
    p.relay.lock().teams_fake.tamper_redeem = Some(Box::new(|r| {
        r["team_id"] = json!("not-a-uuid");
    }));
}

/// The relay pushes nothing on Kim's device topic any more, and closes no
/// team topic of hers: only what her own client does can move its state.
fn no_pushes_to_kim(p: &FakePhoenix) {
    p.relay
        .lock()
        .socket_accounts
        .remove(&device_b().public_identity().ed25519_public);
}

/// The relay lists every pending invite as one into `team`.
pub(super) fn show_invites_as_for(p: &FakePhoenix, team: Uuid) {
    p.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        for i in r["invites"].as_array_mut().unwrap() {
            i["team_id"] = json!(team.to_string());
        }
    }));
}

pub(super) async fn link(owner: &Device, team: Uuid) -> InviteLink {
    let invite = owner.client.create_link_invite(team, None).await.unwrap();
    InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap()
}

/// Kim leaves `team`: the relay applies the leave and never answers.
pub(super) async fn leave_with_the_reply_lost(p: &FakePhoenix, b: &Device, team: Uuid) {
    let _never_released = hold_reply(p, "team_leave");
    let err = b.client.leave_team(team).await.unwrap_err();
    assert!(err.is_transport(), "{err:?}");
}

/// #1374 item 1: the owner removes Kim and invites her straight back,
/// before any sync of hers saw her out of the team. The relay closed her
/// team topic with the removal; that close must not keep her from joining
/// the topic again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejoining_a_team_straight_after_a_removal_joins_its_topic_again() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    wait_teams(&b, "Kim in the team topic", |s| in_topic(s, team)).await;
    a.client.inner.teams.synced().await;
    b.client.inner.teams.synced().await;

    // Kim's sync is held at a list from before the removal until after the
    // rejoin, so none finishes in between.
    let gate = hold_reply(&phoenix, "team_list");
    b.client.refresh_teams();
    arrived(&gate).await;
    a.client.remove_team_member(team, kim_id).await.unwrap();
    let back = link(&a, team).await;
    b.client.redeem_invite_link(&back).await.unwrap();
    gate.release.notify_one();

    wait_teams(&b, "Kim back in the team topic", |s| in_topic(s, team)).await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The same when the connection dropped between the relay's close of the
/// topic and its `team_member_left`, which is not sent again (§7.3): Kim
/// is back in the team by the time she reconnects, and only the close is
/// left to say she was ever out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_topic_closed_before_a_reconnect_is_joined_again_after_it() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team) = platform(&phoenix).await;
    wait_teams(&b, "Kim in the team topic", |s| in_topic(s, team)).await;
    let kim_key = device_b().public_identity().ed25519_public;
    assert!(phoenix.send_raw(
        &kim_key,
        json!([null, null, format!("team:{team}"), "phx_close", {}])
    ));
    wait_teams(&b, "the topic closed", |s| {
        lists(s, team) && !in_topic(s, team)
    })
    .await;
    phoenix.drop_all();
    wait_teams(&b, "Kim back in the team topic", |s| in_topic(s, team)).await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Kim is removed while her laptop sleeps. On its return the client asks
/// to join the topic it still has registered, and is refused. That refusal
/// is about the membership that ended: invited back, she joins the topic,
/// with no reconnect in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_after_a_removal_while_offline_joins_the_topic() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    wait_teams(&b, "Kim in the team topic", |s| in_topic(s, team)).await;
    b.client.inner.teams.synced().await;
    {
        let kim_key = device_b().public_identity().ed25519_public;
        let mut st = phoenix.relay.lock();
        let socket = st.sockets.remove(&kim_key).unwrap();
        (st.teams_fake.teams.get_mut(&team).unwrap().members).retain(|m| *m != kim_id);
        let _ = socket.send(Message::Close(None));
    }
    wait_teams(&b, "the team gone after the reconnect", |s| !lists(s, team)).await;
    sync(&b).await;

    let back = link(&a, team).await;
    b.client.redeem_invite_link(&back).await.unwrap();
    wait_teams(&b, "Kim back in the team topic", |s| in_topic(s, team)).await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1374 item 2: the relay applied Kim's leave and its reply was lost.
/// Once a sync no longer lists the team, it is forgotten as after any
/// leave, so an invite back into it that fails its checks is quarantined.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_whose_reply_was_lost_forgets_the_team() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    assert!(known(&b, team));

    phoenix.relay.lock().teams_fake.silent_leave = true;
    leave_with_the_reply_lost(&phoenix, &b, team).await;
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(!known(&b, team), "a team Kim left is still known");

    let back = link(&a, team).await;
    garble_redeems(&phoenix);
    b.client.redeem_invite_link(&back).await.unwrap_err();
    assert!(quarantined(&b, team), "the failed invite's team is not");
    let members = phoenix.relay.lock().teams_fake.teams[&team].members.clone();
    assert!(!members.contains(&kim_id), "and it was not left");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Kim is out of `team` without this device hearing of it, as after a
/// leave from her other device whose push it missed.
pub(super) fn left_elsewhere(p: &FakePhoenix, team: Uuid, kim: Uuid) {
    (p.relay.lock().teams_fake.teams)
        .get_mut(&team)
        .unwrap()
        .members
        .retain(|m| *m != kim);
}

/// The retry: Kim is already out of the team, this device still shows it,
/// and the relay refuses her leave as not a member's. She asked to leave
/// and the team is no longer listed. A sync that read its list while she
/// was in the team does not settle it, though it finishes after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_refused_as_not_a_member_forgets_the_team() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    let list = hold_reply(&phoenix, "team_list");
    b.client.refresh_teams();
    arrived(&list).await;
    left_elsewhere(&phoenix, team, kim_id);
    let err = b.client.leave_team(team).await.unwrap_err();
    assert_eq!(err.remote_code(), Some(&ErrorCode::Unauthorized), "{err:?}");
    list.release.notify_one();
    b.client.inner.teams.synced().await;
    assert!(!known(&b, team), "a team Kim left is still known");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A sync that runs while a redeem does, which may be joining Kim to the
/// team again, does not settle an unconfirmed leave: the first one after
/// it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_during_a_redeem_does_not_settle_a_leave() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    let redeem = b.client.inner.teams.begin_redeem();
    left_elsewhere(&phoenix, team, kim_id);
    b.client.leave_team(team).await.unwrap_err();
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(known(&b, team), "settled while a redeem ran");
    drop(redeem);
    b.client.inner.teams.synced().await;
    assert!(!known(&b, team));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A leave that failed and changed nothing: the next sync still lists the
/// team, so it stays one of Kim's, and the failed leave is over. A relay
/// that hides the team later cannot use it to make the team look new to a
/// failing redeem, which would take her out of it (#1268).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_leave_of_a_team_still_listed_keeps_it_known() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    phoenix.relay.lock().teams_fake.deny_leave = true;
    b.client.leave_team(team).await.unwrap_err();
    b.client.inner.teams.synced().await;
    assert!(known(&b, team), "still listed, so still Kim's");

    hide(&phoenix, team);
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(known(&b, team), "hiding a team is not leaving it");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Kim's leave lost its reply, and she joined the team again before any
/// sync ran: the old leave is void. A relay that hides the team from the
/// next sync must not get it forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_voids_a_leave_whose_reply_was_lost() {
    rejoin_voids_a_lost_leave(false, false).await;
}

/// The same when the rejoin's own reply was lost: a targeted invite keeps
/// the membership then (#1256).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_whose_reply_was_lost_voids_a_lost_leave() {
    rejoin_voids_a_lost_leave(true, false).await;
}

/// And when the relay showed that invite as one into another team: its word
/// for which team was joined does not keep the old leave alive, in memory
/// or on disk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mislabelled_rejoin_whose_reply_was_lost_voids_a_lost_leave() {
    rejoin_voids_a_lost_leave(true, true).await;
}

async fn rejoin_voids_a_lost_leave(rejoin_reply_lost: bool, mislabelled: bool) {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    // No sync settles the leave before the rejoin is over: none does while
    // a redeem is held to be running.
    let hold = b.client.inner.teams.begin_redeem();
    leave_with_the_reply_lost(&phoenix, &b, team).await;
    if rejoin_reply_lost {
        let invite = a
            .client
            .create_targeted_invite(team, kim_id, None)
            .await
            .unwrap();
        if mislabelled {
            let decoy = Uuid::new_v4();
            show_invites_as_for(&phoenix, decoy);
            sync(&b).await;
            assert_eq!(b.client.teams_snapshot().invites[0].team_id, decoy);
        }
        phoenix.relay.lock().teams_fake.drop_redeem_reply = true;
        let err = b
            .client
            .accept_team_invite(invite.invite_id)
            .await
            .unwrap_err();
        assert!(err.is_transport(), "{err:?}");
    } else {
        let back = link(&a, team).await;
        b.client.redeem_invite_link(&back).await.unwrap();
    }

    hide(&phoenix, team);
    // Any sync that read the list before it was hidden is over.
    sync(&b).await;
    drop(hold);
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(known(&b, team), "the leave from before the rejoin applied");
    assert!(b.client.inner.pins.unconfirmed_leaves().unwrap().is_empty());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay answers Kim's leave only after she joined the team again. The
/// answer is about the membership before, so it does not make the team one
/// she left: hidden by the relay from the next sync, it stays known.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_error_after_a_rejoin_is_void() {
    leave_answered_after_a_rejoin(false).await;
}

/// The same when the late answer is the leave's confirmation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_confirmed_after_a_rejoin_is_void() {
    leave_answered_after_a_rejoin(true).await;
}

async fn leave_answered_after_a_rejoin(confirmed: bool) {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    // No sync settles anything until the leave is answered.
    let hold = b.client.inner.teams.begin_redeem();
    let reply = hold_reply(&phoenix, "team_leave");
    let (left, ()) = tokio::join!(b.client.leave_team(team), async {
        arrived(&reply).await;
        let back = link(&a, team).await;
        b.client.redeem_invite_link(&back).await.unwrap();
        hide(&phoenix, team);
        if confirmed {
            reply.release.notify_one();
        }
    });
    if confirmed {
        left.unwrap();
    } else {
        assert!(left.unwrap_err().is_transport());
    }
    // Any sync that read the list before it was hidden is over.
    sync(&b).await;
    drop(hold);
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(known(&b, team), "a leave from before the rejoin applied");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1374 item 3: a sync read the list and the quarantine table while a
/// redeem ran, and the redeem then quarantined the team it joined. The
/// team disappears at the quarantine, and that sync does not bring it
/// back, whether or not the redeem has returned.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_quarantined_during_a_sync_is_not_shown_by_it() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, _sean_id) = sean(&phoenix).await;
    let (b, _kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = link(&a, team).await;
    b.client.inner.teams.synced().await;
    // Sean's own syncs must not take a reply held for Kim's.
    a.client.close().await;
    no_pushes_to_kim(&phoenix);
    garble_redeems(&phoenix);

    let redeem_reply = hold_reply(&phoenix, "team_invite_redeem");
    let script = async {
        arrived(&redeem_reply).await;
        // Being joined: not shown, and not offered for confirmation.
        sync(&b).await;
        assert!(!lists(&b.client.teams_snapshot(), team));
        assert!(b.client.teams_snapshot().unconfirmed.is_empty());
        // Known through another process: shown, with Sean waiting.
        know(&b, team);
        sync(&b).await;
        assert!(lists(&b.client.teams_snapshot(), team));
        // The next sync has read the list and found nothing quarantined.
        let log = hold_reply(&phoenix, "device_log_get");
        b.client.refresh_teams();
        arrived(&log).await;

        // The redeem fails, quarantines the team and is busy leaving it.
        wait_teams(&b, "in its topic", |s| in_topic(s, team)).await;
        let leaves = topic_leaves(&phoenix, team);
        let leave = hold_reply(&phoenix, "team_leave");
        redeem_reply.release.notify_one();
        arrived(&leave).await;
        assert_eq!(
            topic_leaves(&phoenix, team),
            leaves + 1,
            "still in the topic of a quarantined team"
        );
        assert!(quarantined(&b, team));
        assert!(
            !lists(&b.client.teams_snapshot(), team),
            "a quarantined team is still shown"
        );
        // The held sync finishes; the one after it is held at its list.
        let list = hold_reply(&phoenix, "team_list");
        b.client.refresh_teams();
        log.release.notify_one();
        arrived(&list).await;
        assert!(
            !lists(&b.client.teams_snapshot(), team),
            "a sync from before the quarantine showed the team"
        );
        list.release.notify_one();
        leave.release.notify_one();
    };
    let (redeemed, ()) = tokio::join!(b.client.redeem_invite_link(&invite), script);
    redeemed.unwrap_err();
    b.client.inner.teams.synced().await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1374 item 3, when the redeem could not read the list after failing, and
/// joined another team than the invite was shown for, so that team is not
/// quarantined until the next sync: a sync that started while the redeem
/// ran and ends after it commits nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sync_that_started_during_a_redeem_shows_nothing_after_it() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, _sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(team, kim_id, None)
        .await
        .unwrap();
    let decoy = Uuid::new_v4();
    show_invites_as_for(&phoenix, decoy);
    b.client.refresh_teams();
    wait_teams(&b, "the invite", |s| {
        s.invites.iter().any(|i| i.team_id == decoy)
    })
    .await;
    b.client.inner.teams.synced().await;
    // Sean's own syncs must not take a reply held for Kim's.
    a.client.close().await;
    no_pushes_to_kim(&phoenix);
    // One that was already on its way asks for a sync: over before the redeem.
    sync(&b).await;
    garble_redeems(&phoenix);

    let redeem_reply = hold_reply(&phoenix, "team_invite_redeem");
    let script = async {
        arrived(&redeem_reply).await;
        know(&b, team);
        let log = hold_reply(&phoenix, "device_log_get");
        b.client.refresh_teams();
        arrived(&log).await;
        phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(|r| r["teams"] = json!("?")));
        redeem_reply.release.notify_one();
        log
    };
    let (accepted, log) = tokio::join!(b.client.accept_team_invite(invite.invite_id), script);
    let err = accepted.unwrap_err();
    assert!(!err.is_transport(), "{err:?}");
    assert!(!quarantined(&b, team), "left to the next sync");
    phoenix.relay.lock().teams_fake.tamper_list = None;

    let list = hold_reply(&phoenix, "team_list");
    b.client.refresh_teams();
    log.release.notify_one();
    arrived(&list).await;
    assert!(
        !lists(&b.client.teams_snapshot(), team),
        "a sync from during the redeem showed its team"
    );
    list.release.notify_one();
    b.client.inner.teams.synced().await;
    assert!(quarantined(&b, team));
    assert!(!lists(&b.client.teams_snapshot(), team));
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1374 item 4: another process on the same database and identity left
/// Kim's team, which deleted its known-teams row behind this one's copy.
/// When she is back in the team, this process asks about it like about any
/// other it does not know, and remembers it once she confirmed it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_another_process_left_is_confirmed_when_it_returns() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    assert!(known(&b, team));

    let mine = &b.client.inner.pins;
    let other_process = PinStore::new(mine.db_path().to_path_buf(), b.client.inner.origin.clone());
    left_elsewhere(&phoenix, team, kim_id);
    other_process.forget_known_team(team).unwrap();
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(!known(&b, team));

    add_member(&phoenix, team, kim_id);
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team), "unconfirmed");
    assert!(!known(&b, team), "remembered for being listed");
    confirm(&b, team).await;
    b.client.inner.teams.synced().await;
    assert!(lists(&b.client.teams_snapshot(), team));
    assert!(known(&b, team), "confirmed but not remembered");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1374: the relay lets a sync show the team a targeted accept is
/// joining, garbles the reply, and makes the list unreadable. A sync saw
/// the team by then, though the invite named another, so it is quarantined and hidden at once. Another team the
/// relay slips in only afterwards is hidden too, whatever the relay does
/// with the syncs that follow, until one can quarantine it. The devices of
/// neither's members are asked for a session, though Sean is pinned from
/// before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_awaiting_quarantine_is_hidden_whatever_the_syncs_do() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, old) = platform(&phoenix).await;
    let sean_dev = device_a().public_identity().ed25519_public;
    b.client.leave_team(old).await.unwrap();
    let team = a.client.create_team("Infra").await.unwrap();
    a.client.share_device_with_team(team, true).await.unwrap();
    let late = a.client.create_team("Late").await.unwrap();
    a.client.share_device_with_team(late, true).await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(team, kim_id, None)
        .await
        .unwrap();
    // Shown as one into a team that does not exist, so that what the
    // invite names does not cover the team it joins.
    let decoy = Uuid::new_v4();
    show_invites_as_for(&phoenix, decoy);
    b.client.refresh_teams();
    wait_teams(&b, "the invite", |s| {
        s.invites.iter().any(|i| i.team_id == decoy)
    })
    .await;
    b.client.inner.teams.synced().await;
    a.client.close().await;
    no_pushes_to_kim(&phoenix);
    garble_redeems(&phoenix);
    let ask = || {
        b.client
            .send_contact_connect_request(sean_id, sean_dev, None)
    };
    let not_shared = RelayError::Mismatch("the device is not shared with a team of this account");

    let reply = hold_reply(&phoenix, "team_invite_redeem");
    let unreadable = || {
        phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(|r| r["teams"] = json!("?")));
    };
    let (accepted, ()) = tokio::join!(b.client.accept_team_invite(invite.invite_id), async {
        arrived(&reply).await;
        know(&b, team);
        sync(&b).await;
        let s = b.client.teams_snapshot();
        let shown = s.teams.iter().find(|t| t.team_id == team).unwrap();
        assert_eq!(shown.devices.len(), 1, "Sean's device, already pinned");
        unreadable();
        reply.release.notify_one();
    });
    assert!(!accepted.unwrap_err().is_transport());
    assert!(!lists(&b.client.teams_snapshot(), team), "still shown");
    // Every sync fails.
    sync(&b).await;
    assert!(!lists(&b.client.teams_snapshot(), team));
    assert!(quarantined(&b, team), "left to a sync, which none could do");

    // One that reads the list during another redeem may not quarantine
    // yet: it does not show the late team either.
    let second_redeem = b.client.inner.teams.begin_redeem();
    know(&b, late);
    add_member(&phoenix, late, kim_id);
    phoenix.relay.lock().teams_fake.tamper_list = None;
    sync(&b).await;
    assert!(b.client.teams_snapshot().error.is_none());
    assert!(!lists(&b.client.teams_snapshot(), late), "shown");
    assert!(!quarantined(&b, late));
    assert_eq!(ask().await.unwrap_err(), not_shared, "not quarantined yet");

    drop(second_redeem);
    b.client.inner.teams.synced().await;
    assert!(quarantined(&b, late));
    // The relay puts Kim back into both.
    add_member(&phoenix, team, kim_id);
    add_member(&phoenix, late, kim_id);
    assert_eq!(ask().await.unwrap_err(), not_shared, "quarantined");
    b.client.shutdown().await;
}

/// #1374: Kim's leave lost its reply and she quits, or switches the relay
/// off and on, before a sync settled it. The first list read afterwards
/// does: the team is no longer listed, so it is forgotten.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unconfirmed_leave_survives_a_restart() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    phoenix.relay.lock().teams_fake.silent_leave = true;
    let _unsettled = b.client.inner.teams.begin_redeem();
    leave_with_the_reply_lost(&phoenix, &b, team).await;
    assert!(known(&b, team));

    let b = restart_kim(&phoenix, b).await;
    sync(&b).await;
    assert!(!known(&b, team), "the leave was lost with the restart");
    let rows = b.client.inner.pins.unconfirmed_leaves().unwrap();
    assert!(rows.is_empty(), "settled, so over: {rows:?}");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The row is there before the relay answers, since quitting then is as
/// good as a lost reply; every way a leave ends deletes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leave_is_recorded_from_before_it_is_sent_until_it_is_over() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    let recorded = || (b.client.inner.pins.unconfirmed_leaves().unwrap()).contains(&team);

    // Refused, and still in the team.
    phoenix.relay.lock().teams_fake.refuse_next_leave = Some("rate_limited");
    b.client.leave_team(team).await.unwrap_err();
    assert!(!recorded(), "refused");
    // Unconfirmed, and the next list still has the team.
    phoenix.relay.lock().teams_fake.deny_leave = true;
    let hold = b.client.inner.teams.begin_redeem();
    b.client.leave_team(team).await.unwrap_err();
    assert!(recorded());
    drop(hold);
    b.client.inner.teams.synced().await;
    assert!(!recorded(), "still listed");
    assert!(known(&b, team));
    // Confirmed.
    phoenix.relay.lock().teams_fake.deny_leave = false;
    let reply = hold_reply(&phoenix, "team_leave");
    let (left, ()) = tokio::join!(b.client.leave_team(team), async {
        arrived(&reply).await;
        assert!(recorded(), "not before it was sent");
        reply.release.notify_one();
    });
    left.unwrap();
    assert!(!recorded(), "confirmed");
    // Voided by a rejoin.
    let back = link(&a, team).await;
    b.client.inner.pins.record_leave(team).unwrap();
    b.client.redeem_invite_link(&back).await.unwrap();
    assert!(
        !recorded(),
        "a leave from before the rejoin would outlive it"
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1473: Kim's leave is under way when a second one of the same team is
/// refused for the rate. The first one's `ok` still counts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_leaves_are_answered_separately() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, _kim_id, team) = platform(&phoenix).await;
    b.client.inner.teams.synced().await;
    // No sync settles anything: only the answer can.
    let _hold = b.client.inner.teams.begin_redeem();
    let reply = hold_reply(&phoenix, "team_leave");
    let (left, ()) = tokio::join!(b.client.leave_team(team), async {
        arrived(&reply).await;
        phoenix.relay.lock().teams_fake.refuse_next_leave = Some("rate_limited");
        b.client.leave_team(team).await.unwrap_err();
        let recorded = b.client.inner.pins.unconfirmed_leaves().unwrap();
        assert!(recorded.contains(&team), "the first one is still under way");
        reply.release.notify_one();
    });
    left.unwrap();
    assert!(!known(&b, team), "the confirmed leave was ignored");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1473: Kim was removed while offline, and her client was refused the
/// topic on its return. She redeems a link back before a sync saw her out
/// of the team, so only the redeem can end that refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redeem_ends_a_refused_join_no_sync_saw() {
    let phoenix = FakePhoenix::start().await;
    let (a, _sean_id, b, kim_id, team) = platform(&phoenix).await;
    wait_teams(&b, "Kim in the team topic", |s| in_topic(s, team)).await;
    b.client.inner.teams.synced().await;
    // Every sync but the last is overtaken or fails: the list is unreadable
    // to them from before the reconnect until the redeem.
    let list = hold_reply(&phoenix, "team_list");
    b.client.refresh_teams();
    arrived(&list).await;
    left_elsewhere(&phoenix, team, kim_id);
    let topic = crate::relay::teams::team_topic(team);
    let error = crate::relay::error::RemoteError {
        status: None,
        code: ErrorCode::UnauthorizedTopic,
        message: String::new(),
        retry_after: None,
    };
    let refused = crate::relay::channels::ChannelEvent::JoinFailed { topic, error };
    b.client.inner.teams.observe(&refused, "device:x", kim_id);
    let refused = |s: &TeamsSnapshot| {
        (s.teams.iter()).any(|t| matches!(t.presence, TeamPresence::Refused { .. }))
    };
    assert!(refused(&b.client.teams_snapshot()));

    let back = link(&a, team).await;
    b.client.redeem_invite_link(&back).await.unwrap();
    list.release.notify_one();
    wait_teams(&b, "Kim back in the team topic", |s| in_topic(s, team)).await;
    a.client.shutdown().await;
    b.client.shutdown().await;
}
