//! Teams the relay lists that this device does not recognise (D105, #1542):
//! they are named for the user to confirm or leave, and nothing else is done
//! with them until then.

use std::collections::HashSet;

use serde_json::json;
use uuid::Uuid;

use super::client::{Device, wait_until};
use super::device_a;
use super::fake::FakePhoenix;
use super::teams::{
    confirm, contact, enable_teams, joined_elsewhere, kim, restart_kim, sean, wait_teams,
};
use super::teams_invites::{arrived, hold_reply};
use super::teams_leave::{garble_redeems, known, lists, quarantined, show_invites_as_for, sync};
use super::teams_withheld::frames;
use crate::db::Database;
use crate::relay::error::RelayError;
use crate::relay::pins::PinStore;
use crate::relay::teams::ContactStatus;

fn unconfirmed(d: &Device) -> Vec<Uuid> {
    let s = d.client.teams_snapshot();
    s.unconfirmed.iter().map(|t| t.team_id).collect()
}

/// `team` is only named: nobody in it (Sean) is looked at, shown or pinned,
/// and this device (Kim's) neither enters it nor acts in it.
async fn assert_only_named(phoenix: &FakePhoenix, b: &Device, sean_id: Uuid, team: Uuid) {
    let s = b.client.teams_snapshot();
    assert_eq!(unconfirmed(b), [team]);
    assert_eq!(s.unconfirmed[0].name, "Trap");
    assert_eq!(s.unconfirmed[0].owner_name.as_deref(), Some("Sean"));
    assert!(!lists(&s, team) && contact(&s, sean_id).is_none(), "{s:#?}");
    assert!(b.client.pin(sean_id).unwrap().is_none(), "pinned");
    assert!(!known(b, team) && !quarantined(b, team));
    assert_eq!(
        frames(phoenix, &format!("team:{team}"), "phx_join"),
        1,
        "only Sean"
    );

    let sean_dev = device_a().public_identity().ed25519_public;
    let asked = b
        .client
        .send_contact_connect_request(sean_id, sean_dev, None);
    let not_shared = RelayError::Mismatch("the device is not shared with a team of this account");
    assert_eq!(asked.await.unwrap_err(), not_shared);
    let shown = b.client.share_device_with_team(team, true).await;
    assert_eq!(shown.unwrap_err(), RelayError::TeamUnconfirmed);
    let invited = b.client.create_link_invite(team, None).await;
    assert_eq!(invited.unwrap_err(), RelayError::TeamUnconfirmed);
}

/// D105: the relay lists an invite as one into A, joins Kim to B, garbles
/// the reply and lists B only later, as if she had joined it on another
/// device. B is only named, also after a restart, until she confirms it.
/// That then lasts too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_joined_behind_another_invite_waits_for_the_user() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let trap = a.client.create_team("Trap").await.unwrap();
    a.client.share_device_with_team(trap, true).await.unwrap();
    wait_teams(&a, "Sean in its topic", |s| lists(s, trap)).await;
    a.client.inner.teams.synced().await;
    let invite = a.client.create_targeted_invite(trap, kim_id, None);
    let invite = invite.await.unwrap().invite_id;
    let shown = Uuid::new_v4();
    show_invites_as_for(&phoenix, shown);
    sync(&b).await;
    garble_redeems(&phoenix);
    phoenix.relay.lock().teams_fake.tamper_list = Some(Box::new(move |r| {
        r["teams"] = json!([]);
        for i in r["invites"].as_array_mut().unwrap() {
            i["team_id"] = json!(shown.to_string());
        }
    }));
    b.client.accept_team_invite(invite).await.unwrap_err();
    assert!(quarantined(&b, shown), "the one it was shown for");
    sync(&b).await;
    assert!(unconfirmed(&b).is_empty(), "the relay still hides it");

    phoenix.relay.lock().teams_fake.tamper_list = None;
    sync(&b).await;
    assert_only_named(&phoenix, &b, sean_id, trap).await;
    let b = restart_kim(&phoenix, b).await;
    sync(&b).await;
    assert_only_named(&phoenix, &b, sean_id, trap).await;

    b.client.confirm_teams(&[trap]).unwrap();
    assert!(unconfirmed(&b).is_empty(), "at once");
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(lists(&s, trap));
    let sean = contact(&s, sean_id).unwrap();
    assert_eq!(sean.status, ContactStatus::Pinned);
    let b = restart_kim(&phoenix, b).await;
    sync(&b).await;
    assert!(lists(&b.client.teams_snapshot(), trap), "asked again");
    assert!(unconfirmed(&b).is_empty());
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The same when the reply is lost, which keeps the membership: Kim accepted
/// the team she was shown, not the one the relay joined her to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accept_without_an_answer_vouches_only_for_the_team_it_showed() {
    for honest in [true, false] {
        let phoenix = FakePhoenix::start().await;
        enable_teams(&phoenix);
        let (a, _sean_id) = sean(&phoenix).await;
        let (b, kim_id) = kim(&phoenix).await;
        let team = a.client.create_team("Platform").await.unwrap();
        let invite = a.client.create_targeted_invite(team, kim_id, None);
        let invite = invite.await.unwrap().invite_id;
        if !honest {
            show_invites_as_for(&phoenix, Uuid::new_v4());
        }
        sync(&b).await;
        phoenix.relay.lock().teams_fake.drop_redeem_reply = true;
        b.client.accept_team_invite(invite).await.unwrap_err();
        phoenix.relay.lock().teams_fake.tamper_list = None;
        sync(&b).await;
        assert_eq!(lists(&b.client.teams_snapshot(), team), honest);
        assert_eq!(unconfirmed(&b).is_empty(), honest);
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}

/// Earlier builds wrote every team they showed to the known teams. So after
/// an update they are all there, with nothing to confirm.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_asks_about_no_team_it_showed_before() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    // As those builds left it: the row, and nothing else on this device.
    let team = joined_elsewhere(&phoenix, "Platform", &[sean_id, kim_id]);
    let db = rusqlite::Connection::open(b.client.inner.pins.db_path()).unwrap();
    let row = "INSERT INTO relay_known_teams (relay_origin, team_id) VALUES (?1, ?2)";
    let origin = b.client.inner.origin.as_str();
    db.execute(row, [origin, &team.to_string()]).unwrap();
    drop(db);

    let b = restart_kim(&phoenix, b).await;
    sync(&b).await;
    let s = b.client.teams_snapshot();
    assert!(lists(&s, team) && s.unconfirmed.is_empty(), "{s:#?}");
    assert!(!s.first_teams);
    assert_eq!(contact(&s, sean_id).unwrap().status, ContactStatus::Pinned);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// A new device of the account knows no team, so its first list can be
/// confirmed as a whole. Later ones are asked about by themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_teams_can_be_confirmed_together() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let first = [
        joined_elsewhere(&phoenix, "One", &[kim_id]),
        joined_elsewhere(&phoenix, "Two", &[kim_id]),
    ];
    sync(&b).await;
    assert_eq!(HashSet::from_iter(unconfirmed(&b)), HashSet::from(first));
    assert!(b.client.teams_snapshot().first_teams);

    b.client.confirm_teams(&first).unwrap();
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(first.iter().all(|t| lists(&s, *t)) && !s.first_teams);
    let later = joined_elsewhere(&phoenix, "Three", &[kim_id]);
    sync(&b).await;
    assert_eq!(unconfirmed(&b), [later]);
    assert!(!b.client.teams_snapshot().first_teams);
    b.client.shutdown().await;
}

/// Only what the user was shown can be confirmed: the ids come from the UI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_team_that_waits_can_be_confirmed() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "One", &[kim_id]);
    let unseen = Uuid::new_v4();
    sync(&b).await;
    let refused = b.client.confirm_teams(&[unseen]).unwrap_err();
    assert_eq!(refused, RelayError::TeamNotWaiting);
    b.client.confirm_teams(&[unseen, team]).unwrap();
    assert!(known(&b, team) && !known(&b, unseen));
    b.client.shutdown().await;
}

/// Leaving one is the ordinary leave. It is gone at once and not asked about
/// again, and a later invite into it is judged like any other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unconfirmed_team_can_be_left() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "One", &[kim_id]);
    sync(&b).await;
    // Nothing but the leave itself can take it off the screen.
    {
        let mut st = phoenix.relay.lock();
        st.teams_fake.silent_leave = true;
        st.teams_fake.tamper_list = Some(Box::new(|r| r["teams"] = json!("?")));
    }
    b.client.leave_team(team).await.unwrap();
    assert!(unconfirmed(&b).is_empty(), "before a sync read the list");
    phoenix.relay.lock().teams_fake.tamper_list = None;
    b.client.refresh_teams();
    b.client.inner.teams.synced().await;
    assert!(unconfirmed(&b).is_empty() && !known(&b, team));
    let members = phoenix.relay.lock().teams_fake.teams.get(&team).cloned();
    assert!(members.is_none_or(|t| !t.members.contains(&kim_id)));
    b.client.shutdown().await;
}

/// The user's own new team is known from the relay's answer on, and a sync
/// that lists it before that does not offer it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_created_here_needs_no_confirmation() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, _kim_id) = kim(&phoenix).await;
    b.client.inner.teams.synced().await;
    let reply = hold_reply(&phoenix, "team_create");
    let (mine, ()) = tokio::join!(b.client.create_team("Mine"), async {
        arrived(&reply).await;
        sync(&b).await;
        assert!(unconfirmed(&b).is_empty(), "offered while it is created");
        reply.release.notify_one();
    });
    let mine = mine.unwrap();
    assert!(known(&b, mine));
    b.client.inner.teams.synced().await;
    let s = b.client.teams_snapshot();
    assert!(lists(&s, mine) && s.unconfirmed.is_empty());
    b.client.shutdown().await;
}

/// A relay cannot get a team confirmed by naming it as the one just created.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_team_cannot_have_the_id_of_an_unconfirmed_one() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "One", &[kim_id]);
    sync(&b).await;
    phoenix.relay.lock().teams_fake.create_answers = Some(team);
    b.client.create_team("Mine").await.unwrap_err();
    assert!(!known(&b, team));
    sync(&b).await;
    assert_eq!(unconfirmed(&b), [team]);
    b.client.shutdown().await;
}

/// The reply to a create is lost, though the relay made the team: the next
/// list shows it as Kim's own, so she is not asked about it, where one click
/// on Leave would delete it. Only a new team can be it, with the name she
/// gave and nobody else in it, and only on that first list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_whose_create_got_no_answer_is_recognised() {
    #[derive(Debug, PartialEq)]
    enum Case {
        Made,
        OtherName,
        OtherOwner,
        OtherMember,
        Older,
        Later,
    }
    use Case::*;
    for case in [Made, OtherName, OtherOwner, OtherMember, Older, Later] {
        let phoenix = FakePhoenix::start().await;
        enable_teams(&phoenix);
        let (a, sean_id) = sean(&phoenix).await;
        let (b, kim_id) = kim(&phoenix).await;
        let older = (case == Older).then(|| joined_elsewhere(&phoenix, "Mine", &[kim_id]));
        sync(&b).await;
        phoenix.relay.lock().teams_fake.drop_create_reply = true;
        let before = phoenix.relay.lock().teams_fake.teams.len();
        let (created, ()) = tokio::join!(b.client.create_team("Mine"), async {
            wait_until(|| phoenix.relay.lock().teams_fake.teams.len() > before).await;
            let mut st = phoenix.relay.lock();
            let teams = &mut st.teams_fake.teams;
            if matches!(case, Older | Later) {
                // The relay did not make it after all.
                teams.retain(|id, _| Some(*id) == older);
                return;
            }
            let t = teams.values_mut().next().unwrap();
            match case {
                OtherName => t.name = "Other".into(),
                OtherOwner => t.owner = sean_id,
                OtherMember => t.members.push(sean_id),
                _ => {}
            }
        });
        assert!(created.unwrap_err().is_transport());
        sync(&b).await;
        if case == Later {
            joined_elsewhere(&phoenix, "Mine", &[kim_id]);
            sync(&b).await;
        }
        let s = b.client.teams_snapshot();
        assert_eq!(s.teams.len(), usize::from(case == Made), "{case:?}");
        assert_eq!(s.unconfirmed.is_empty(), case == Made, "{case:?}");
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}

/// Not while an invite is being checked: what appears then may be what the
/// invite joined. The first settled sync decides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_create_waits_for_an_invite_being_checked() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    sync(&b).await;
    let teams = &b.client.inner.teams;
    let redeem = teams.begin_redeem();
    teams.create_lost("Mine", HashSet::new());
    let mine = joined_elsewhere(&phoenix, "Mine", &[kim_id]);
    sync(&b).await;
    assert!(!known(&b, mine));
    drop(redeem);
    teams.synced().await;
    assert!(known(&b, mine));
    b.client.shutdown().await;
}

/// The row says what Leave does to a team the user owns.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unconfirmed_team_of_the_users_own_says_so() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let mut want = std::collections::HashMap::new();
    for (members, owned, only) in [
        (vec![kim_id], true, true),
        (vec![kim_id, sean_id], true, false),
        (vec![sean_id, kim_id], false, false),
    ] {
        want.insert(joined_elsewhere(&phoenix, "One", &members), (owned, only));
    }
    sync(&b).await;
    let s = b.client.teams_snapshot();
    let got = |t: &crate::relay::teams::UnconfirmedTeam| (t.team_id, (t.owned, t.only_member));
    assert_eq!(
        s.unconfirmed
            .iter()
            .map(got)
            .collect::<std::collections::HashMap<_, _>>(),
        want
    );
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// The relay says the redeem did not run, for the rate limit: that joined
/// nothing, so it makes no team known.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rate_limited_accept_vouches_for_nothing() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (a, _sean_id) = sean(&phoenix).await;
    let (b, kim_id) = kim(&phoenix).await;
    let team = a.client.create_team("Platform").await.unwrap();
    let invite = a.client.create_targeted_invite(team, kim_id, None);
    let invite = invite.await.unwrap().invite_id;
    sync(&b).await;
    phoenix.relay.lock().teams_fake.refuse_redeem = Some("rate_limited");
    b.client.accept_team_invite(invite).await.unwrap_err();
    assert!(!known(&b, team));
    super::teams::add_member(&phoenix, team, kim_id);
    sync(&b).await;
    assert_eq!(unconfirmed(&b), [team]);
    a.client.shutdown().await;
    b.client.shutdown().await;
}

/// Another process on the same database (a second instance of the app)
/// confirmed it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmation_in_another_process_counts() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "One", &[kim_id]);
    sync(&b).await;
    let mine = &b.client.inner.pins;
    let other = PinStore::new(mine.db_path().to_path_buf(), b.client.inner.origin.clone());
    other.remember_teams(&HashSet::from([team])).unwrap();
    sync(&b).await;
    assert!(lists(&b.client.teams_snapshot(), team) && unconfirmed(&b).is_empty());
    b.client.shutdown().await;
}

/// Removing the relay from this device forgets what was confirmed there, and
/// nothing of another relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_relay_forgets_the_confirmations() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "One", &[kim_id]);
    confirm(&b, team).await;
    let mine = &b.client.inner.pins;
    let origin = crate::relay::encoding::RelayOrigin::parse("https://other.example").unwrap();
    let other = PinStore::new(mine.db_path().to_path_buf(), origin);
    other.remember_teams(&HashSet::from([team])).unwrap();
    let db = Database::open(mine.db_path()).unwrap();
    db.relay_forget_origin(b.client.inner.origin.as_str())
        .unwrap();
    assert!(mine.known_teams().unwrap().is_empty());
    assert!(other.known_teams().unwrap().contains(&team));
    b.client.shutdown().await;
}

/// Without the known teams no listed one can be told from one the user never
/// saw: nothing is shown as either, and the snapshot says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_known_teams_show_nothing_new() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    b.client.inner.teams.synced().await;
    let db = rusqlite::Connection::open(b.client.inner.pins.db_path()).unwrap();
    db.execute("ALTER TABLE relay_known_teams RENAME TO away", [])
        .unwrap();
    // One that read the table before is over.
    sync(&b).await;
    joined_elsewhere(&phoenix, "One", &[kim_id]);
    sync(&b).await;
    let s = b.client.teams_snapshot();
    assert!(s.teams.is_empty() && s.unconfirmed.is_empty(), "{s:#?}");
    assert!(s.error.is_some());
    db.execute("ALTER TABLE away RENAME TO relay_known_teams", [])
        .unwrap();
    sync(&b).await;
    assert_eq!(unconfirmed(&b).len(), 1);
    assert!(b.client.teams_snapshot().error.is_none());
    b.client.shutdown().await;
}

/// A team that is about to be quarantined is not offered any more, at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_team_awaiting_quarantine_cannot_be_confirmed() {
    let phoenix = FakePhoenix::start().await;
    enable_teams(&phoenix);
    let (b, kim_id) = kim(&phoenix).await;
    let team = joined_elsewhere(&phoenix, "One", &[kim_id]);
    sync(&b).await;
    assert_eq!(unconfirmed(&b), [team]);
    let _hold = b.client.inner.teams.begin_redeem();
    b.client.inner.teams.quarantine_new_since(HashSet::new());
    assert!(unconfirmed(&b).is_empty());
    let refused = b.client.confirm_teams(&[team]).unwrap_err();
    assert_eq!(refused, RelayError::TeamNotWaiting);
    b.client.shutdown().await;
}

#[cfg(not(windows))]
mod mailbox {
    use super::super::device_b;
    use super::super::share::{
        acked, db_path, documents_root, drain, enable_mailbox, forge, received, write_doc,
    };
    use super::super::share_identity::{fetches, inject};
    use super::*;
    use crate::relay::share::{ShareError, ShareTarget};

    /// A document from someone in an unconfirmed team is neither opened nor
    /// lost, and nothing is shared with that team. Once Sean confirms the team
    /// it arrives by itself; once he leaves, it is dropped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_item_from_an_unconfirmed_team_waits_for_the_user() {
        for confirms in [true, false] {
            let phoenix = FakePhoenix::start().await;
            enable_teams(&phoenix);
            enable_mailbox(&phoenix);
            let (a, sean_id) = sean(&phoenix).await;
            let (b, kim_id) = kim(&phoenix).await;
            let team = joined_elsewhere(&phoenix, "Trap", &[kim_id, sean_id]);
            sync(&a).await;
            let origin = phoenix.relay.origin.clone();
            let item = inject(&phoenix, forge(&origin, &device_b(), kim_id));
            drain(&a).await;
            assert!(received(&a).is_empty() && !acked(&phoenix, item));
            assert_eq!(fetches(&phoenix, item), 0, "held on the relay");

            let doc = write_doc(&a, "Plan", "<p>plan</p>");
            let target = ShareTarget::Team { team_id: team };
            let (db, root) = (db_path(&a), documents_root(&a));
            let shared = a
                .client
                .share_document(&db, &root, &doc, None, target, None);
            let refused = shared.await.unwrap_err();
            assert!(
                matches!(refused, ShareError::InvalidTarget(_)),
                "{refused:?}"
            );

            if confirms {
                a.client.confirm_teams(&[team]).unwrap();
            } else {
                a.client.leave_team(team).await.unwrap();
            }
            a.client.inner.teams.synced().await;
            a.client.mailbox().fetched().await;
            assert!(acked(&phoenix, item), "confirms: {confirms}");
            assert_eq!(received(&a).len(), usize::from(confirms));
            a.client.shutdown().await;
            b.client.shutdown().await;
        }
    }

    /// The sync that follows a confirmation can't read the list, because of
    /// the rate limit say: it is tried again by itself, and then the team is
    /// shown, its item arrives and the error is gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_confirmation_survives_a_failed_sync() {
        let phoenix = FakePhoenix::start().await;
        enable_teams(&phoenix);
        enable_mailbox(&phoenix);
        let (a, sean_id) = sean(&phoenix).await;
        let (b, kim_id) = kim(&phoenix).await;
        let team = joined_elsewhere(&phoenix, "One", &[kim_id, sean_id]);
        sync(&a).await;
        let origin = phoenix.relay.origin.clone();
        let item = inject(&phoenix, forge(&origin, &device_b(), kim_id));
        drain(&a).await;
        {
            let mut st = phoenix.relay.lock();
            st.teams_fake.list_error = Some("rate_limited");
            st.retry_after = Some(1);
        }
        a.client.confirm_teams(&[team]).unwrap();
        a.client.inner.teams.synced().await;
        let s = a.client.teams_snapshot();
        assert!(!lists(&s, team) && s.error.is_some(), "{s:#?}");
        phoenix.relay.lock().teams_fake.list_error = None;
        wait_until(|| acked(&phoenix, item)).await;
        assert_eq!(received(&a).len(), 1);
        let s = a.client.teams_snapshot();
        assert!(lists(&s, team) && s.error.is_none(), "{s:#?}");
        a.client.shutdown().await;
        b.client.shutdown().await;
    }

    /// Kim is in two teams Sean's device doesn't know. Leaving one, here or
    /// on another device, decides nothing while she is in the other.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_item_waits_while_one_team_of_its_sender_does() {
        for here in [true, false] {
            let phoenix = FakePhoenix::start().await;
            enable_teams(&phoenix);
            enable_mailbox(&phoenix);
            let (a, sean_id) = sean(&phoenix).await;
            let (b, kim_id) = kim(&phoenix).await;
            let teams =
                ["One", "Two"].map(|name| joined_elsewhere(&phoenix, name, &[kim_id, sean_id]));
            sync(&a).await;
            let origin = phoenix.relay.origin.clone();
            let item = inject(&phoenix, forge(&origin, &device_b(), kim_id));
            drain(&a).await;
            for (team, dropped) in teams.into_iter().zip([false, true]) {
                assert!(!acked(&phoenix, item));
                if here {
                    a.client.leave_team(team).await.unwrap();
                } else {
                    phoenix.relay.lock().teams_fake.teams.remove(&team);
                    a.client.refresh_teams();
                }
                a.client.inner.teams.synced().await;
                a.client.mailbox().fetched().await;
                assert_eq!(acked(&phoenix, item), dropped, "here: {here}");
            }
            assert!(received(&a).is_empty());
            a.client.shutdown().await;
            b.client.shutdown().await;
        }
    }

    /// Sean trusts Kim already, through another team. While they share it
    /// her item arrives at once. If only the unconfirmed team is left, it
    /// waits, and leaving that one delivers it: he still trusts her.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_item_of_someone_trusted_arrives_after_leave() {
        let phoenix = FakePhoenix::start().await;
        enable_mailbox(&phoenix);
        let (a, sean_id, b, kim_id, team) = super::super::teams::platform(&phoenix).await;
        let other = joined_elsewhere(&phoenix, "Trap", &[kim_id, sean_id]);
        sync(&a).await;
        assert_eq!(unconfirmed(&a), [other]);
        let origin = phoenix.relay.origin.clone();
        let first = inject(&phoenix, forge(&origin, &device_b(), kim_id));
        drain(&a).await;
        assert!(acked(&phoenix, first) && received(&a).len() == 1);

        a.client.leave_team(team).await.unwrap();
        a.client.inner.teams.synced().await;
        let second = inject(&phoenix, forge(&origin, &device_b(), kim_id));
        drain(&a).await;
        assert!(!acked(&phoenix, second));
        a.client.leave_team(other).await.unwrap();
        a.client.inner.teams.synced().await;
        a.client.mailbox().fetched().await;
        assert!(acked(&phoenix, second));
        assert_eq!(received(&a).len(), 2, "dropped");
        a.client.shutdown().await;
        b.client.shutdown().await;
    }
}
