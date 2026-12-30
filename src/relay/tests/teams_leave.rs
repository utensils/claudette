//! Leaving, being removed and coming back (#1374, left by the reviews of
//! #1366): a rejoin after a removal, a leave whose reply was lost, a sync
//! that ran into a failing redeem, and a second process on the same
//! database.

use serde_json::json;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::client::Device;
use super::fake::FakePhoenix;
use super::teams::{add_member, enable_teams, kim, platform, sean, wait_teams};
use super::teams_invites::{arrived, hold_reply};
use super::{device_a, device_b};
use crate::relay::error::{ErrorCode, RelayError};
use crate::relay::pins::PinStore;
use crate::relay::teams::{InviteLink, TeamPresence, TeamsSnapshot};

fn lists(s: &TeamsSnapshot, team: Uuid) -> bool {
    s.teams.iter().any(|t| t.team_id == team)
}

fn in_topic(s: &TeamsSnapshot, team: Uuid) -> bool {
    s.teams
        .iter()
        .any(|t| t.team_id == team && t.presence == TeamPresence::Joined)
}

fn known(d: &Device, team: Uuid) -> bool {
    d.client.inner.pins.known_teams().unwrap().contains(&team)
}

fn quarantined(d: &Device, team: Uuid) -> bool {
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

async fn sync(d: &Device) {
    d.client.refresh_teams();
    d.client.inner.teams.synced().await;
}

/// Hide `team` from every `team_list` from now on.
fn hide(p: &FakePhoenix, team: Uuid) {
    let hidden = json!(team.to_string());
    p.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        r["teams"]
            .as_array_mut()
            .unwrap()
            .retain(|t| t["team_id"] != hidden);
    }));
}

/// Make the relay garble every redeem reply, after applying the redeem.
fn garble_redeems(p: &FakePhoenix) {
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

async fn link(owner: &Device, team: Uuid) -> InviteLink {
    let invite = owner.client.create_link_invite(team, None).await.unwrap();
    InviteLink::parse(invite.url.as_ref().unwrap().expose()).unwrap()
}

/// Kim leaves `team`: the relay applies the leave and never answers.
async fn leave_with_the_reply_lost(p: &FakePhoenix, b: &Device, team: Uuid) {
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
fn left_elsewhere(p: &FakePhoenix, team: Uuid, kim: Uuid) {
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
    rejoin_voids_a_lost_leave(false).await;
}

/// The same when the rejoin's own reply was lost: a targeted invite keeps
/// the membership then (#1256).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rejoin_whose_reply_was_lost_voids_a_lost_leave() {
    rejoin_voids_a_lost_leave(true).await;
}

async fn rejoin_voids_a_lost_leave(rejoin_reply_lost: bool) {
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
        // Being joined: shown, with Sean waiting for the invite's checks.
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

/// #1374 item 3, when the redeem could not read the list after failing, so
/// nothing is quarantined until the next sync: a sync that started while
/// the redeem ran and ends after it commits nothing.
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
    wait_teams(&b, "the invite", |s| !s.invites.is_empty()).await;
    b.client.inner.teams.synced().await;
    // Sean's own syncs must not take a reply held for Kim's.
    a.client.close().await;
    no_pushes_to_kim(&phoenix);
    garble_redeems(&phoenix);

    let redeem_reply = hold_reply(&phoenix, "team_invite_redeem");
    let script = async {
        arrived(&redeem_reply).await;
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
/// When she is back in the team, this process remembers it again, so a
/// relay that hides it cannot make it look new to a failing redeem.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_another_process_left_is_remembered_when_it_returns() {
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
    assert!(lists(&b.client.teams_snapshot(), team));
    assert!(known(&b, team), "listed again but not remembered");
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// #1374: the relay lets a sync show the team a targeted accept is
/// joining, garbles the reply, and makes the list unreadable, so that the
/// redeem quarantines nothing itself. The team is hidden at once, whatever
/// the relay does with the syncs that follow, and its members' devices are
/// not asked for a session, though Sean is pinned from before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_awaiting_quarantine_is_hidden_whatever_the_syncs_do() {
    let phoenix = FakePhoenix::start().await;
    let (a, sean_id, b, kim_id, old) = platform(&phoenix).await;
    let sean_dev = device_a().public_identity().ed25519_public;
    b.client.leave_team(old).await.unwrap();
    let team = a.client.create_team("Infra").await.unwrap();
    a.client.share_device_with_team(team, true).await.unwrap();
    let invite = a
        .client
        .create_targeted_invite(team, kim_id, None)
        .await
        .unwrap();
    wait_teams(&b, "the invite", |s| !s.invites.is_empty()).await;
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
    assert!(!quarantined(&b, team), "no sync could");

    // One that reads the list during another redeem may not quarantine
    // yet: it does not show the team either.
    let second_redeem = b.client.inner.teams.begin_redeem();
    phoenix.relay.lock().teams_fake.tamper_list = None;
    sync(&b).await;
    assert!(b.client.teams_snapshot().error.is_none());
    assert!(!lists(&b.client.teams_snapshot(), team), "shown again");
    assert!(!quarantined(&b, team));
    assert_eq!(ask().await.unwrap_err(), not_shared, "not quarantined yet");

    drop(second_redeem);
    b.client.inner.teams.synced().await;
    assert!(quarantined(&b, team));
    // The relay puts Kim back.
    add_member(&phoenix, team, kim_id);
    assert_eq!(ask().await.unwrap_err(), not_shared, "quarantined");
    b.client.shutdown().await;
}
