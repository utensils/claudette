//! What ends a bot from outside: a reset, sleep, a delete.

use super::*;
use crate::agent_host::SessionLiveness;

const BUSY: SessionLiveness = SessionLiveness {
    busy: true,
    needs_attention: false,
    background: false,
    steerable: false,
    remote_control: false,
};

/// How a turn ends whose process was killed.
const KILLED: TurnEnd = TurnEnd {
    completed_ok: false,
    stopped_by_user: false,
    needs_attention: false,
};

impl Fixture {
    fn sleeps(&self, asleep: bool) {
        self.db().set_workspace_sleeping("w1", asleep).unwrap();
    }

    async fn is_killed(&self, session: &str) {
        self.host.set_idle(session);
        self.executor.on_turn_end(session, KILLED).await;
    }

    fn is_asleep(&self) -> bool {
        self.db().list_workspaces().unwrap()[0].sleeping
    }

    /// Every way the executor starts something by itself.
    async fn look(&self) {
        self.executor.tick(Utc::now()).await.unwrap();
        self.executor.settle_turns(Utc::now()).await;
        self.executor.drive(None).await;
    }
}

/// A reset calls the hook first and then kills the agent.
#[tokio::test]
async fn a_reset_stops_a_step_with_several_bots_without_a_retry() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker", "second"]).await;
    let first = session(&agents[0]);
    f.executor.on_user_stop(first).await;
    f.is_killed(first).await;
    f.look().await;
    assert_eq!(f.status(&run), R::Stopped);
    assert!(f.agents(&run).iter().all(|a| a.error.is_none()));
    assert_eq!(f.sends().len(), 2, "no try was repeated");
    // The caller stops the agent of the session it resets.
    assert_eq!(f.stops(), [session(&agents[1])]);
}

#[tokio::test]
async fn sleep_stops_bots_that_work_and_bots_that_wait() {
    let f = Fixture::new();
    add_writer(&f.db(), "writer");
    let (working, agents) = f.running(&["talker", "second"]).await;
    f.host.set_live(&f.chat, BUSY);
    let waiting = f.saved(&["writer"]).await;
    f.executor.drive(Some(&waiting)).await;
    f.sleeps(true);
    f.executor.stop_workspace_runs("w1").await;
    f.is_killed(session(&agents[0])).await;
    f.host.set_idle(&f.chat);
    f.look().await;
    assert_eq!(f.status(&working), R::Stopped);
    assert_eq!(f.status(&waiting), R::Stopped);
    assert_eq!((f.sends().len(), f.is_asleep()), (2, true));
}

/// The app sets the flag first. Whatever happens before it stops the runs, or
/// if it dies there, ends them as stopped too.
#[tokio::test]
async fn nothing_starts_in_a_sleeping_workspace() {
    // One that waits.
    let f = Fixture::new();
    add_writer(&f.db(), "writer");
    f.host.set_live(&f.chat, BUSY);
    let run = f.saved(&["writer"]).await;
    f.executor.drive(Some(&run)).await;
    f.sleeps(true);
    f.host.set_idle(&f.chat);
    f.executor.settle_turns(Utc::now()).await;
    assert_eq!((f.status(&run), f.sends().len()), (R::Stopped, 0));

    // One whose agent is killed is not tried again.
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker", "second"]).await;
    f.sleeps(true);
    f.is_killed(session(&agents[0])).await;
    assert_eq!((f.status(&run), f.sends().len()), (R::Stopped, 2));

    // One that would get a reminder.
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    f.sleeps(true);
    f.turn_ends(session(&agents[0])).await;
    assert_eq!((f.status(&run), f.sends().len()), (R::Stopped, 1));

    // One that nobody told.
    let f = Fixture::new();
    let (run, _) = f.running(&["talker"]).await;
    f.sleeps(true);
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
}

/// Sleep comes while the bot's launch waits to send.
#[tokio::test]
async fn a_launch_overtaken_by_sleep_sends_nothing() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let bot = session(&agents[0]).to_string();
    f.host.set_idle(&bot);
    let lock = f.host.session_locks().send_lock(&bot);
    let sending = lock.lock().await;
    let reminder = f.executor.on_turn_end(&bot, OK);
    tokio::pin!(reminder);
    let brief = Duration::from_millis(100);
    assert!(tokio::time::timeout(brief, &mut reminder).await.is_err());
    f.sleeps(true);
    drop(sending);
    reminder.await;
    assert_eq!((f.status(&run), f.sends().len()), (R::Stopped, 1));
}

/// Sleep comes after the last look, while the app is about to save the
/// message. The run is stopped at once, so its row no longer says that a bot is
/// at work.
#[tokio::test]
async fn a_send_overtaken_by_sleep_does_not_wake_the_workspace() {
    let f = Fixture::new();
    let run = f.saved(&["talker"]).await;
    *f.host.send_delay.lock().unwrap() = Duration::from_millis(300);
    let launch = f.executor.drive(Some(&run));
    let sleep = async {
        while f.sends().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        f.sleeps(true);
        f.executor.stop_workspace_runs("w1").await;
    };
    futures::join!(launch, sleep);
    f.look().await;
    assert!(f.is_asleep());
    assert_eq!((f.status(&run), f.sends().len()), (R::Stopped, 1));
    assert!(f.host.live.lock().unwrap().is_empty(), "no turn began");
}

#[tokio::test]
async fn the_owners_call_wakes_a_sleeping_workspace() {
    let f = Fixture::new();
    f.sleeps(true);
    // One that is refused leaves it asleep.
    f.refused(&["nobody"]).await;
    assert!(f.is_asleep());
    let (run, _) = f.running(&["talker"]).await;
    assert!(!f.is_asleep());
    assert_eq!((f.status(&run), f.sends().len()), (R::Running, 1));
}

#[tokio::test]
async fn a_delete_settles_the_runs_without_waiting_for_the_agents() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker", "second"]).await;
    f.executor.settle_workspace_runs("w1").unwrap();
    assert_eq!((f.status(&run), f.stops().len()), (R::Stopped, 0));
    f.is_killed(session(&agents[0])).await;
    assert_eq!(f.sends().len(), 2);
    // The delete failed after that: the agents are stopped later.
    f.executor.drive(None).await;
    assert_eq!(f.stops(), [session(&agents[1])], "the one still at work");
}

#[tokio::test]
async fn what_was_deleted_is_forgotten() {
    let f = Fixture::new();
    add_writer(&f.db(), "writer");
    let (_, agents) = f.running(&["writer"]).await;
    let bot = session(&agents[0]).to_string();
    let (runtime, locks) = (&f.executor.runtime, f.host.session_locks());
    let remembered = || {
        let turns = runtime.turns.known().contains("w1");
        let bots = runtime.known_sessions().contains(&bot);
        (turns, bots, locks.known().contains(&bot))
    };
    f.executor.forget_deleted().await.unwrap();
    assert_eq!(remembered(), (true, true, true), "it still exists");

    f.executor.settle_workspace_runs("w1").unwrap();
    f.db().delete_workspace_with_summary("w1").unwrap();
    f.executor.forget_deleted().await.unwrap();
    assert_eq!(remembered(), (true, true, true), "its turn is running");

    f.host.live.lock().unwrap().clear();
    let lock = locks.send_lock(&bot);
    let held = lock.lock().await;
    f.executor.forget_deleted().await.unwrap();
    assert!(Arc::ptr_eq(&lock, &locks.send_lock(&bot)), "it is held");
    drop(held);
    drop(lock);
    // The next look, as every 30 seconds.
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(remembered(), (false, false, false));
    assert_eq!(runtime.known_sessions().len(), 0, "the origin too");
}

/// Somebody at the door keeps the workspace's one door.
#[tokio::test]
async fn a_workspace_with_a_turn_on_its_way_is_not_forgotten() {
    let f = Fixture::new();
    let turns = f.executor.turns();
    let live = f.host.live_sessions();
    let starting = turns.begin(&f.path, &f.chat, live).await.unwrap();
    turns.forget("w1");
    assert!(turns.known().contains("w1"));
    drop(starting);
    turns.forget("w1");
    assert!(turns.known().is_empty());
}
