//! Bots that edit files, and whose turn it is.

use std::collections::HashMap;

use super::*;
use crate::agent_host::SessionLiveness;
use crate::db::NewReviewLink;
use crate::workflow::workspace_turn::{
    Closing, InUse, StartedTurn, TurnRefused, check_recorded, is_workspace_busy,
};

const BUSY: SessionLiveness = SessionLiveness {
    busy: true,
    needs_attention: false,
    background: false,
    steerable: false,
    remote_control: false,
};

impl Fixture {
    fn with_writers() -> Self {
        let f = Self::new();
        add_writer(&f.db(), "writer");
        add_writer(&f.db(), "editor");
        f
    }

    /// What every turn start of a chat does.
    async fn begin(&self, session: &str) -> Result<StartedTurn, TurnRefused> {
        let live = self.host.live_sessions();
        self.executor.turns().begin(&self.path, session, live).await
    }

    async fn chat_is_refused(&self) -> bool {
        match self.begin(&self.chat).await {
            Ok(_) => false,
            Err(e) => {
                assert!(is_workspace_busy(&e.to_string()), "{e}");
                // A process that only has the database says the same, unless
                // the bot has reported and only ends its turn.
                true
            }
        }
    }

    fn waits_for(&self, run: &str) -> Option<String> {
        let run = self.db().get_workflow_run(run).unwrap().unwrap();
        run.waiting_for
    }

    async fn settle(&self) {
        self.executor.settle_turns(Utc::now()).await;
    }

    fn background_stops(&self) -> usize {
        let stop = |call: &&Call| matches!(call, Call::StopBackground { .. });
        self.host.calls().iter().filter(stop).count()
    }

    /// Asked for, and held up by the chat's agent.
    async fn waiting(&self) -> String {
        self.host.set_live(&self.chat, BUSY);
        let run = self.saved(&["writer"]).await;
        self.executor.drive(Some(&run)).await;
        assert_eq!(self.waits_for(&run), Some(format!("chat:{}", self.chat)));
        run
    }

    /// The writer at work, and its session.
    async fn editing(&self) -> (String, String) {
        let (run, agents) = self.running(&["writer"]).await;
        assert!(self.chat_is_refused().await);
        (run, session(&agents[0]).to_string())
    }
}

#[tokio::test]
async fn an_editing_bot_waits_for_whatever_an_agent_still_does() {
    let working = [
        BUSY,
        SessionLiveness {
            background: true,
            ..Default::default()
        },
        SessionLiveness {
            needs_attention: true,
            ..Default::default()
        },
    ];
    for live in working {
        let f = Fixture::with_writers();
        f.host.set_live(&f.chat, live);
        let run = f.saved(&["writer"]).await;
        f.executor.drive(Some(&run)).await;
        f.settle().await;
        assert_eq!(f.host.calls(), [], "{live:?}");
        assert_eq!(f.waits_for(&run), Some(format!("chat:{}", f.chat)));
        assert_eq!(f.agent(&run).deadline, None, "waiting uses no time");
        assert!(
            !f.chat_is_refused().await,
            "a bot that waits holds nobody up"
        );

        f.host.set_idle(&f.chat);
        f.settle().await;
        assert_eq!(f.waits_for(&run), None);
        assert_eq!(f.sends()[0].2.permission, "standard");
        assert!(f.sends()[0].1.contains("You may change files"));
        assert!(f.chat_is_refused().await);
        assert_eq!(*f.env.turns.lock().unwrap(), ["w1"]);
    }
}

#[tokio::test]
async fn an_editing_bot_waits_while_remote_control_is_on() {
    let f = Fixture::with_writers();
    let remote = SessionLiveness {
        remote_control: true,
        ..Default::default()
    };
    f.host.set_live(&f.chat, remote);
    let run = f.saved(&["writer"]).await;
    f.executor.drive(Some(&run)).await;
    let waits = Some(format!("remote_control:{}", f.chat));
    assert_eq!(f.waits_for(&run), waits);
    assert_eq!(f.host.calls(), []);
}

#[tokio::test]
async fn agents_of_another_workspace_hold_nobody_up() {
    let f = Fixture::with_writers();
    let db = f.db();
    let mut other = make_workspace("w2", "r1", "other");
    other.worktree_path = Some("/elsewhere".into());
    db.insert_workspace(&other).unwrap();
    let chat = db.default_session_id_for_workspace("w2").unwrap().unwrap();
    f.host.set_live(&chat, BUSY);
    f.editing().await;
    assert!(f.begin(&chat).await.is_ok());
}

/// The time between a send's check and its live turn.
#[tokio::test]
async fn an_editing_bot_waits_for_a_turn_that_is_on_its_way() {
    let f = Fixture::with_writers();
    let starting = f.begin(&f.chat).await.unwrap();
    // Other chats are free to work beside it.
    let second = f.db().create_chat_session("w1").unwrap();
    drop(f.begin(&second.id).await.unwrap());
    let run = f.saved(&["writer"]).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.waits_for(&run), Some(format!("chat:{}", f.chat)));
    assert_eq!(f.host.calls(), []);
    drop(starting);
    f.settle().await;
    assert_eq!(f.sends().len(), 1);
}

/// From the look at who works until the turn is recorded, no chat turn
/// starts. Without that, one could begin right after the look.
#[tokio::test]
async fn no_turn_begins_while_a_bot_takes_its_own() {
    let f = Fixture::with_writers();
    let (looked, look) = tokio::sync::oneshot::channel::<()>();
    let live = async {
        look.await.unwrap();
        HashMap::new()
    };
    let take = f
        .executor
        .turns()
        .take(&f.path, "w1", "run", "action", live);
    let begin = f.begin(&f.chat);
    tokio::pin!(take, begin);
    let brief = Duration::from_millis(100);
    // The bot sees no turn on its way, and still looks for live ones.
    assert!(tokio::time::timeout(brief, &mut take).await.is_err());
    assert!(tokio::time::timeout(brief, &mut begin).await.is_err());
    looked.send(()).unwrap();
    let taking = take.await.unwrap().expect("nobody works");
    assert!(tokio::time::timeout(brief, &mut begin).await.is_err());
    drop(taking);
    assert!(begin.await.is_ok());
}

/// Many chats and a bot at once: never a chat turn and the bot together.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_chat_and_an_editing_bot_never_begin_together() {
    for _ in 0..15 {
        let f = Fixture::with_writers();
        let run = f.saved(&["writer"]).await;
        let chat = async {
            let turn = f.begin(&f.chat).await;
            if turn.is_ok() {
                // As a send does: live before the turn stops counting.
                tokio::time::sleep(Duration::from_millis(2)).await;
                f.host.set_live(&f.chat, BUSY);
            }
            turn.is_ok()
        };
        let (chat_works, ()) = futures::join!(chat, f.executor.drive(Some(&run)));
        assert_ne!(chat_works, f.sends().len() == 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_editing_bots_never_work_at_once() {
    for two_apps in [false, true] {
        for _ in 0..15 {
            let f = Fixture::with_writers();
            // A second app on the same database shares nothing in memory.
            let other = match two_apps {
                true => executor(&f.host, &f.env),
                false => f.executor.clone(),
            };
            let first = f.saved(&["writer"]).await;
            let second = f.saved(&["editor"]).await;
            let (a, b) = (f.executor.clone(), other.clone());
            let (one, two) = (first.clone(), second.clone());
            let a = tokio::spawn(async move { a.drive(Some(&one)).await });
            let b = tokio::spawn(async move { b.drive(Some(&two)).await });
            a.await.unwrap();
            b.await.unwrap();
            // The second may have asked before the first had a session to name.
            f.settle().await;
            other.settle_turns(Utc::now()).await;
            let sends = f.sends();
            assert_eq!(sends.len(), 1, "two_apps: {two_apps}");
            let waits = f.waits_for(&first).or(f.waits_for(&second));
            assert_eq!(waits, Some(format!("bot:{}", sends[0].0)));

            // The other one follows.
            let winner = if f.waits_for(&first).is_none() {
                &f.executor
            } else {
                &other
            };
            winner.submit_report(&sends[0].0, &answer()).await.unwrap();
            f.host.set_idle(&sends[0].0);
            for _ in 0..2 {
                f.settle().await;
                other.settle_turns(Utc::now()).await;
            }
            assert_eq!(f.sends().len(), 2);
        }
    }
}

#[tokio::test]
async fn a_bot_that_reported_keeps_the_turn_until_its_agent_is_idle() {
    let f = Fixture::with_writers();
    let (_, bot) = f.editing().await;
    check_recorded(&f.db(), &f.chat).unwrap_err();
    assert!(f.begin(&bot).await.is_ok(), "its own session goes on");
    f.executor.submit_report(&bot, &answer()).await.unwrap();
    f.settle().await;
    assert!(f.chat_is_refused().await);
    assert_eq!(f.stops(), Vec::<String>::new());
    f.host.set_idle(&bot);
    f.env.turns.lock().unwrap().clear();
    f.settle().await;
    assert!(!f.chat_is_refused().await);
    assert_eq!(*f.env.turns.lock().unwrap(), ["w1"], "the window is told");
    assert!(f.executor.turns().in_use().is_empty());
}

#[tokio::test]
async fn what_a_bot_leaves_behind_is_stopped() {
    let f = Fixture::with_writers();
    let (_, bot) = f.editing().await;
    f.executor.submit_report(&bot, &answer()).await.unwrap();
    // Within its time it may end its turn.
    f.settle().await;
    assert_eq!(f.stops(), Vec::<String>::new());
    let background = SessionLiveness {
        background: true,
        ..Default::default()
    };
    f.host.set_live(&bot, background);
    f.settle().await;
    // No turn is left to stop, so that is not tried.
    assert_eq!(f.stops(), Vec::<String>::new());
    assert_eq!(f.background_stops(), 1);
    assert!(!f.chat_is_refused().await);

    // A turn that never ends is stopped when the time is up.
    let f = Fixture::with_writers();
    let (_, bot) = f.editing().await;
    f.executor.submit_report(&bot, &answer()).await.unwrap();
    let later = Utc::now() + chrono::Duration::days(1);
    f.executor.settle_turns(later).await;
    assert_eq!(f.stops(), [bot]);
    assert!(!f.chat_is_refused().await);
}

/// Stop and the time limit find a turn with a command in the background, or
/// only the command.
#[tokio::test]
async fn a_background_command_does_not_outlive_a_stopped_bot() {
    for (busy, end) in [
        (true, "stop button"),
        (false, "stop button"),
        (true, "stop in tab"),
        (true, "time limit"),
        (false, "time limit"),
    ] {
        let f = Fixture::with_writers();
        let (run, bot) = f.editing().await;
        let working = SessionLiveness {
            busy,
            background: true,
            ..Default::default()
        };
        f.host.set_live(&bot, working);
        match end {
            "stop button" => f.executor.stop_run(&run).await.unwrap(),
            "stop in tab" => {
                // The caller stops the turn, and only that.
                f.executor.on_user_stop(&bot).await;
                f.host.stop_agent(&bot).await.unwrap();
                assert!(f.chat_is_refused().await, "the command still runs");
                f.settle().await;
            }
            _ => {
                let later = Utc::now() + chrono::Duration::days(1);
                f.executor.tick(later).await.unwrap();
            }
        }
        assert_eq!(f.stops().len(), usize::from(busy), "{busy} {end}");
        assert_eq!(f.background_stops(), 1, "{busy} {end}");
        assert!(!f.chat_is_refused().await, "{busy} {end}");
    }
}

#[tokio::test]
async fn a_stop_that_does_not_help_is_not_repeated_every_second() {
    let f = Fixture::with_writers();
    let (_, bot) = f.editing().await;
    f.executor.submit_report(&bot, &answer()).await.unwrap();
    f.host.fail.lock().unwrap().insert(Op::StopBackground);
    let background = SessionLiveness {
        background: true,
        ..Default::default()
    };
    f.host.set_live(&bot, background);
    let now = Utc::now();
    for second in 0..30 {
        let at = now + chrono::Duration::seconds(second);
        f.executor.settle_turns(at).await;
    }
    assert_eq!((f.stops().len(), f.background_stops()), (0, 1));
    assert!(f.chat_is_refused().await);
    // Later it is tried again, and then the turn is free.
    f.host.fail.lock().unwrap().clear();
    f.executor
        .settle_turns(now + chrono::Duration::seconds(30))
        .await;
    assert_eq!(f.background_stops(), 2);
    assert!(!f.chat_is_refused().await);
}

/// Everything that ends a bot gives the turn back.
#[tokio::test]
async fn the_turn_is_released_however_the_bot_ends() {
    let ends = [
        "stop button",
        "stop in tab",
        "time limit",
        "turn error",
        "closed tab",
        "closed chat",
        "archived",
    ];
    for end in ends {
        let f = Fixture::with_writers();
        let (run, bot) = f.editing().await;
        match end {
            "stop button" => f.executor.stop_run(&run).await.unwrap(),
            "stop in tab" => {
                f.executor.on_user_stop(&bot).await;
                f.host.set_idle(&bot);
            }
            "time limit" => {
                let later = Utc::now() + chrono::Duration::days(1);
                f.executor.tick(later).await.unwrap();
            }
            "turn error" => {
                f.host.set_idle(&bot);
                let failed = TurnEnd {
                    completed_ok: false,
                    ..OK
                };
                f.executor.on_turn_end(&bot, failed).await;
            }
            "closed tab" => f.executor.on_session_closed(&bot).await,
            "closed chat" => f.executor.on_session_closed(&f.chat).await,
            _ => f.executor.stop_workspace_runs("w1").await,
        }
        assert!(f.agent(&run).finished_at.is_some(), "{end}");
        assert!(!f.chat_is_refused().await, "{end}");
        check_recorded(&f.db(), &f.chat).unwrap();
        f.settle().await;
        assert!(f.executor.turns().in_use().is_empty(), "{end}");
    }
}

#[tokio::test]
async fn a_send_that_fails_releases_the_turn() {
    let f = Fixture::with_writers();
    f.host.fail.lock().unwrap().insert(Op::Send);
    let run = f.saved(&["writer"]).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.agent(&run).status, A::Failed);
    assert!(!f.chat_is_refused().await);
}

/// The app is gone, and its bot with it. Nothing was settled.
#[tokio::test]
async fn a_crash_releases_the_turn_and_the_bot_goes_on_after_it() {
    let mut f = Fixture::with_writers();
    let (run, bot) = f.editing().await;
    f.restart();
    check_recorded(&f.db(), &f.chat).unwrap();
    // The owner is faster than the bot.
    let turn = f.begin(&f.chat).await.unwrap();
    f.host.set_live(&f.chat, BUSY);
    drop(turn);
    f.open_app().await;
    assert_eq!(f.sends().len(), 0);
    assert_eq!(f.waits_for(&run), Some(format!("chat:{}", f.chat)));
    assert!(!f.chat_is_refused().await);
    // A turn the owner starts in the bot's tab meanwhile is not the bot's.
    f.turn_ends(&bot).await;
    assert_eq!(f.agent(&run).status, A::Running);
    assert_eq!(f.sends().len(), 0);

    f.host.set_idle(&f.chat);
    f.settle().await;
    let sends = f.sends();
    assert_eq!((sends.len(), sends[0].0.as_str()), (1, bot.as_str()));
    assert!(f.chat_is_refused().await);
}

/// The owner's own turn in the tab of a bot that waits says nothing about the
/// bot, unless the owner stops it.
#[tokio::test]
async fn a_turn_in_a_waiting_bots_tab_only_ends_it_by_a_stop() {
    for stopped_by_user in [false, true] {
        let mut f = Fixture::with_writers();
        let (run, bot) = f.editing().await;
        f.restart();
        f.host.set_live(&f.chat, BUSY);
        f.open_app().await;
        assert!(f.waits_for(&run).is_some());
        let failed = TurnEnd {
            completed_ok: false,
            stopped_by_user,
            ..OK
        };
        f.executor.on_turn_end(&bot, failed).await;
        let expected = match stopped_by_user {
            true => (R::Stopped, A::Cancelled),
            false => (R::Running, A::Running),
        };
        assert_eq!((f.status(&run), f.agent(&run).status), expected);
        assert_eq!(f.waits_for(&run).is_some(), !stopped_by_user);
    }
}

/// A bot that is refused before it gets its turn leaves nothing behind that
/// says the run waits.
#[tokio::test]
async fn a_run_that_moves_on_no_longer_waits() {
    let f = Fixture::with_writers();
    let run = f.waiting().await;
    let waits = f.waits_for(&run);
    // The branch moves under the bot, which waits as before.
    let moved = Event::CommitChanged {
        commit: Some("c9".into()),
    };
    let applied = f.executor.apply(&run, &moved, None).unwrap();
    assert!(matches!(applied, Applied::Changed(c) if c.actions.is_empty()));
    assert_eq!(f.waits_for(&run), waits);

    let action = f.agent(&run).action_id;
    f.executor.fail(&run, &action, reason::TURN_ERROR).unwrap();
    assert_eq!(f.agents(&run)[0].status, A::Failed);
    assert_eq!(f.waits_for(&run), None);
}

#[tokio::test]
async fn a_waiting_bot_can_be_stopped() {
    let f = Fixture::with_writers();
    let run = f.waiting().await;
    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(
        (f.status(&run), f.agent(&run).status),
        (R::Stopped, A::Cancelled)
    );
    f.host.set_idle(&f.chat);
    f.settle().await;
    f.executor.drive(None).await;
    assert_eq!(f.host.calls(), []);
}

#[tokio::test]
async fn a_waiting_bot_still_waits_after_a_restart() {
    let mut f = Fixture::with_writers();
    let run = f.waiting().await;
    f.restart();
    f.host.set_live(&f.chat, BUSY);
    f.open_app().await;
    assert_eq!(f.waits_for(&run), Some(format!("chat:{}", f.chat)));
    assert_eq!(f.host.calls(), []);
    f.host.set_idle(&f.chat);
    f.settle().await;
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn read_only_bots_neither_wait_nor_are_waited_for() {
    let f = Fixture::with_writers();
    f.host.set_live(&f.chat, BUSY);
    let (_, readers) = f.running(&["talker"]).await;
    f.host.set_idle(&f.chat);
    // The reader still works.
    let (_, _) = f.editing().await;
    let (_, more) = f.running(&["second"]).await;
    for reader in [&readers[0], &more[0]] {
        assert!(f.begin(session(reader)).await.is_ok());
        check_recorded(&f.db(), session(reader)).unwrap();
    }
}

#[tokio::test]
async fn an_editing_bot_is_reminded_in_its_own_turn() {
    let f = Fixture::with_writers();
    let (run, bot) = f.editing().await;
    f.turn_ends(&bot).await;
    assert_eq!(f.sends().len(), 2);
    assert!(f.chat_is_refused().await);
    f.turn_ends(&bot).await;
    assert_eq!(f.agent(&run).status, A::Failed);
    assert!(!f.chat_is_refused().await);
}

#[tokio::test]
async fn an_editing_bot_is_refused_where_a_pull_request_is_reviewed() {
    let f = Fixture::with_writers();
    let db = f.db();
    let mut review = make_workspace("review", "r1", "review-7");
    review.worktree_path = Some(f.dir.path().to_str().unwrap().into());
    let link = NewReviewLink {
        number: 7,
        url: "https://github.com/o/r/pull/7",
        title: "t",
        head_sha: "abc",
    };
    db.insert_review_workspace(&review, link).unwrap();
    let chat = db.default_session_id_for_workspace("review").unwrap();
    let request = |handle: &str| StartBots {
        workspace_id: "review".into(),
        chat_session_id: chat.clone().unwrap(),
        ..f.request(&[handle])
    };
    let refused = f.executor.start_bots(request("writer")).await.unwrap_err();
    assert_eq!(refused.code(), "bot_review_workspace");
    assert_eq!(db.list_workflow_runs("review").unwrap(), []);
    f.executor.start_bots(request("talker")).await.unwrap();
}

// ----- the order of those that wait -----

impl Fixture {
    /// Which of `runs` were sent to, in that order.
    fn order(&self, runs: &[String]) -> Vec<usize> {
        let run_of = |to: &str| {
            let has = |run: &String| {
                let mut agents = self.agents(run).into_iter();
                agents.any(|a| a.chat_session_id.as_deref() == Some(to))
            };
            runs.iter().position(has).unwrap()
        };
        self.sends().iter().map(|(to, _, _)| run_of(to)).collect()
    }

    /// The bot that works answers and is idle, and the next one gets its turn.
    async fn next(&self) {
        let bot = self.sends().last().unwrap().0.clone();
        self.executor.submit_report(&bot, &answer()).await.unwrap();
        self.host.set_idle(&bot);
        self.settle().await;
        // One that was tried before the one ahead of it.
        self.settle().await;
    }
}

#[tokio::test]
async fn bots_that_wait_start_in_the_order_they_were_called() {
    for restarted in [false, true] {
        let mut f = Fixture::with_writers();
        f.host.set_live(&f.chat, BUSY);
        let mut runs = Vec::new();
        for n in 0..6 {
            runs.push(f.saved(&[["writer", "editor"][n % 2]]).await);
        }
        // Whoever asks first gets no place for it.
        for run in runs.iter().rev() {
            f.executor.drive(Some(run)).await;
        }
        if restarted {
            f.restart();
            f.host.set_live(&f.chat, BUSY);
            f.open_app().await;
        }
        // Tries that find the workspace busy again.
        for _ in 0..3 {
            f.settle().await;
        }
        assert_eq!(f.sends().len(), 0);
        f.host.set_idle(&f.chat);
        f.settle().await;
        f.settle().await;
        for sent in 1..=runs.len() {
            let expected: Vec<_> = (0..sent).collect();
            assert_eq!(f.order(&runs), expected, "restarted: {restarted}");
            f.next().await;
        }
        assert!(f.executor.turns().in_use().is_empty());
    }
}

/// The workspace is free, and the later call is faster.
#[tokio::test]
async fn a_later_bot_does_not_pass_one_that_was_called_first() {
    let f = Fixture::with_writers();
    let first = f.saved(&["writer"]).await;
    let second = f.saved(&["editor"]).await;
    let runs = [first, second];
    f.executor.drive(Some(&runs[1])).await;
    assert_eq!(f.host.calls(), []);
    assert_eq!(f.waits_for(&runs[1]).as_deref(), Some("bot:"));
    f.settle().await;
    assert_eq!(f.sends().len(), 0, "nor by asking again");
    f.executor.drive(Some(&runs[0])).await;
    assert_eq!(f.order(&runs), [0]);
    f.settle().await;
    let working = f.sends()[0].0.clone();
    assert_eq!(f.waits_for(&runs[1]), Some(format!("bot:{working}")));
    f.next().await;
    assert_eq!(f.order(&runs), [0, 1]);
}

/// All at once, from two apps: the order is in what they share.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_order_holds_when_all_ask_at_once() {
    for _ in 0..15 {
        let f = Fixture::with_writers();
        let other = executor(&f.host, &f.env);
        let mut runs = Vec::new();
        for _ in 0..4 {
            runs.push(f.saved(&["writer"]).await);
        }
        let asking = runs.iter().rev().enumerate().map(|(n, run)| {
            let app = [&f.executor, &other][n % 2].clone();
            let run = run.clone();
            tokio::spawn(async move { app.drive(Some(&run)).await })
        });
        for asked in asking.collect::<Vec<_>>() {
            asked.await.unwrap();
        }
        assert_eq!(f.order(&runs), [0]);
    }
}

#[tokio::test]
async fn a_bot_that_is_stopped_or_fails_leaves_the_line() {
    let f = Fixture::with_writers();
    f.host.set_live(&f.chat, BUSY);
    let mut runs = Vec::new();
    for _ in 0..3 {
        runs.push(f.saved(&["writer"]).await);
    }
    f.executor.drive(None).await;
    f.executor.stop_run(&runs[0]).await.unwrap();
    // Its copy of the bot cannot be read, so it never gets a turn.
    f.db()
        .execute_batch(&format!(
            "UPDATE workflow_run_agents SET bot_json = '{{}}' WHERE run_id = '{}'",
            runs[1]
        ))
        .unwrap();
    f.host.set_idle(&f.chat);
    f.executor.drive(Some(&runs[2])).await;
    assert_eq!(f.sends().len(), 1);
    assert_eq!(f.waits_for(&runs[2]), None);
}

/// Another process may have saved an older call. The bot at work still gets its
/// reminder.
#[tokio::test]
async fn a_bot_at_work_does_not_go_back_in_line() {
    let f = Fixture::with_writers();
    let (_, bot) = f.editing().await;
    let older = f.saved(&["editor"]).await;
    f.db()
        .execute_batch(&format!(
            "UPDATE workflow_runs SET created_at = '2000-01-01T00:00:00.000000Z'
             WHERE id = '{older}'"
        ))
        .unwrap();
    f.turn_ends(&bot).await;
    let sends = f.sends();
    assert_eq!((sends.len(), &sends[1].0), (2, &bot));
}

/// Longer than any test: what happens before it was not found by the safety
/// net.
const NEVER: Duration = Duration::from_secs(3600);

impl Fixture {
    fn watch(&self, safety_net: Duration) -> tokio::task::JoinHandle<()> {
        let executor = self.executor.clone();
        tokio::spawn(async move { executor.watch_turns(safety_net).await })
    }

    /// Give the watcher the time to do what it can.
    async fn quiet(&self) {
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    async fn sent(&self, count: usize) {
        soon(|| self.sends().len() == count).await;
    }

    /// A workspace with a writer that waits for its chat.
    async fn second_workspace(&self) -> (String, String) {
        let db = self.db();
        let mut other = make_workspace("w2", "r1", "other");
        other.worktree_path = Some(self.dir.path().join("repo").to_str().unwrap().into());
        db.insert_workspace(&other).unwrap();
        let chat = db.default_session_id_for_workspace("w2").unwrap().unwrap();
        self.host.set_live(&chat, BUSY);
        let start = StartBots {
            workspace_id: "w2".into(),
            chat_session_id: chat.clone(),
            chat_message_id: None,
            ..self.request(&["writer"])
        };
        let run = self.executor.start_bots(start).await.unwrap();
        self.executor.drive(Some(&run)).await;
        assert_eq!(self.waits_for(&run), Some(format!("chat:{chat}")));
        (run, chat)
    }
}

async fn soon(done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("it did not happen");
}

#[tokio::test]
async fn a_waiting_bot_begins_when_an_agent_does_less() {
    let f = Fixture::with_writers();
    let watcher = f.watch(NEVER);
    f.waiting().await;
    f.host.set_idle(&f.chat);
    f.quiet().await;
    assert_eq!(f.sends().len(), 0, "nobody said so");
    f.executor.turns().changed("w1");
    f.sent(1).await;

    // The end of the app ends the loop.
    f.executor.turns().close();
    let ended = tokio::time::timeout(Duration::from_secs(5), watcher).await;
    ended.expect("the loop ends").unwrap();
}

#[tokio::test]
async fn a_waiting_bot_begins_when_a_send_failed() {
    let f = Fixture::with_writers();
    let _watcher = f.watch(NEVER);
    let starting = f.begin(&f.chat).await.unwrap();
    let run = f.saved(&["writer"]).await;
    f.executor.drive(Some(&run)).await;
    assert!(f.waits_for(&run).is_some());
    f.quiet().await;
    assert_eq!(f.sends().len(), 0);
    drop(starting);
    f.sent(1).await;
}

/// Three bots in line. Each begins when the agent of the one before is idle.
#[tokio::test]
async fn the_next_bot_begins_when_the_one_before_is_done() {
    let f = Fixture::with_writers();
    add_writer(&f.db(), "third");
    let _watcher = f.watch(NEVER);
    let mut freed = f.executor.turns().freed();
    let (_, bot) = f.editing().await;
    let second = f.saved(&["editor"]).await;
    let third = f.saved(&["third"]).await;
    f.executor.drive(None).await;
    assert!(f.waits_for(&second).is_some() && f.waits_for(&third).is_some());

    f.executor.submit_report(&bot, &answer()).await.unwrap();
    f.quiet().await;
    assert_eq!(f.sends().len(), 1, "its agent still ends its turn");
    assert!(!freed.has_changed().unwrap());
    f.host.set_idle(&bot);
    f.executor.turns().changed("w1");
    f.sent(2).await;
    assert_eq!(f.waits_for(&second), None);
    let told = tokio::time::timeout(Duration::from_secs(5), freed.changed()).await;
    told.expect("whoever was refused is told").unwrap();

    f.executor.stop_run(&second).await.unwrap();
    f.executor.turns().changed("w1");
    f.sent(3).await;
    assert_eq!(f.waits_for(&third), None);
}

/// The one that is next in line is stopped, so the one after it is next. The
/// run says that itself.
#[tokio::test]
async fn a_bot_begins_when_the_one_before_it_no_longer_waits() {
    let f = Fixture::with_writers();
    let _watcher = f.watch(NEVER);
    let first = f.waiting().await;
    let second = f.saved(&["editor"]).await;
    f.executor.drive(Some(&second)).await;
    f.host.set_idle(&f.chat);
    f.quiet().await;
    assert_eq!(f.sends().len(), 0);
    f.executor.stop_run(&first).await.unwrap();
    f.sent(1).await;
    assert_eq!(f.waits_for(&second), None);
}

#[tokio::test]
async fn the_safety_net_finds_what_nobody_said() {
    let f = Fixture::with_writers();
    f.waiting().await;
    let _watcher = f.watch(Duration::from_millis(50));
    f.host.set_idle(&f.chat);
    f.sent(1).await;
}

/// The stop waits for a send that hangs. Nobody looks at that workspace a
/// second time meanwhile, and another one goes on.
#[tokio::test]
async fn a_slow_stop_holds_up_no_other_workspace() {
    let f = Fixture::with_writers();
    let (_, bot) = f.editing().await;
    let (_, other_chat) = f.second_workspace().await;
    f.executor.submit_report(&bot, &answer()).await.unwrap();
    let background = SessionLiveness {
        background: true,
        ..Default::default()
    };
    f.host.set_live(&bot, background);
    let lock = f.host.session_locks().send_lock(&bot);
    let sending = lock.lock().await;
    let _watcher = f.watch(NEVER);
    f.executor.turns().changed("w1");
    f.quiet().await;
    assert_eq!(f.background_stops(), 0, "it waits for the send");

    f.host.set_idle(&other_chat);
    f.executor.turns().changed("w2");
    f.sent(2).await;

    for _ in 0..5 {
        f.executor.turns().changed("w1");
        f.quiet().await;
        assert!(f.executor.turns().due().is_empty(), "somebody looks at it");
    }
    drop(sending);
    soon(|| f.background_stops() == 1).await;
    soon(|| !f.executor.turns().in_use().contains("w1")).await;
    assert_eq!(f.background_stops(), 1);
}

/// The chat ends its turn when the run already waits, but its bot cannot be
/// tried again yet: the look that follows at once finds it taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_while_the_bot_is_still_taken_is_seen_afterwards() {
    let f = Fixture::with_writers();
    let _watcher = f.watch(NEVER);
    f.host.set_live(&f.chat, BUSY);
    let run = f.saved(&["writer"]).await;
    let (host, chat, executor) = (f.host.clone(), f.chat.clone(), f.executor.clone());
    *f.env.on_update.lock().unwrap() = Some(Box::new(move || {
        host.set_idle(&chat);
        executor.turns().changed("w1");
        // On its own thread, so that the watcher's look is over by then.
        std::thread::sleep(Duration::from_millis(500));
    }));
    let executor = f.executor.clone();
    let id = run.clone();
    tokio::spawn(async move { executor.drive(Some(&id)).await })
        .await
        .unwrap();
    f.sent(1).await;
    assert_eq!(f.waits_for(&run), None);
}

/// The chat ends its turn at any moment around the bot's own look, and says so
/// once. The bot must begin without the safety net.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_end_of_a_turn_is_missed() {
    for delay in 0..16 {
        let f = Fixture::with_writers();
        let _watcher = f.watch(NEVER);
        f.host.set_live(&f.chat, BUSY);
        let run = f.saved(&["writer"]).await;
        let ends = async {
            tokio::time::sleep(Duration::from_micros(delay * 600)).await;
            f.host.set_idle(&f.chat);
            f.executor.turns().changed("w1");
        };
        let executor = f.executor.clone();
        let drive = tokio::spawn(async move { executor.drive(Some(&run)).await });
        ends.await;
        drive.await.unwrap();
        f.sent(1).await;
        f.executor.turns().close();
    }
}

// ----- closing a workspace that nobody works in -----

impl Fixture {
    async fn close(&self) -> Result<Closing, InUse> {
        let idle = std::future::ready(Ok(()));
        self.executor
            .turns()
            .close_if_idle(&self.path, "w1", idle)
            .await
    }
}

#[tokio::test]
async fn no_turn_begins_in_a_workspace_that_is_being_closed() {
    let f = Fixture::with_writers();
    let closing = f.close().await.unwrap();
    let refused = f.begin(&f.chat).await.err().unwrap();
    assert_eq!(refused, TurnRefused::Closing);
    // Senders that wait for a bot wait for this too.
    assert!(is_workspace_busy(&refused.to_string()));
    assert_eq!(f.close().await.unwrap_err(), InUse::Closing);
    // A bot called now does not begin either.
    let run = f.saved(&["writer"]).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.sends(), []);
    // It was not archived after all.
    drop(closing);
    assert!(f.begin(&f.chat).await.is_ok());
    f.settle().await;
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn a_workspace_in_use_is_not_closed() {
    let f = Fixture::new();
    // A send on its way, before its agent is live.
    let begun = f.begin(&f.chat).await.unwrap();
    assert_eq!(f.close().await.unwrap_err(), InUse::TurnStarting);
    drop(begun);
    // What the caller knows.
    let working = std::future::ready(Err(InUse::Working("a question is open".into())));
    let turns = f.executor.turns();
    let refused = turns.close_if_idle(&f.path, "w1", working).await;
    assert_eq!(
        refused.unwrap_err(),
        InUse::Working("a question is open".into())
    );
    // And that left the workspace open.
    drop(f.begin(&f.chat).await.unwrap());

    let (run, agents) = f.running(&["talker"]).await;
    assert_eq!(f.close().await.unwrap_err(), InUse::Run(run.clone()));
    f.executor.stop_run(&run).await.unwrap();
    // A message to a bot that only reads, after its run.
    let begun = f.begin(session(&agents[0])).await.unwrap();
    assert_eq!(f.close().await.unwrap_err(), InUse::TurnStarting);
    drop(begun);
    let closing = f.close().await.unwrap();
    let refused = f.begin(session(&agents[0])).await.err();
    assert_eq!(refused, Some(TurnRefused::Closing));
    drop(closing);

    // A database that cannot be read says nothing.
    let nowhere = f.dir.path();
    let idle = std::future::ready(Ok(()));
    let refused = turns.close_if_idle(nowhere, "w1", idle).await;
    assert!(matches!(refused, Err(InUse::Unknown(_))), "{refused:?}");
}

/// A send and an archive at the same moment: one of them wins, never both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_and_a_close_never_both_go_ahead() {
    let f = Arc::new(Fixture::new());
    let mut won = [0, 0];
    for _ in 0..100 {
        let start = Arc::new(tokio::sync::Barrier::new(2));
        let send = {
            let (f, start) = (f.clone(), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                f.begin(&f.chat).await
            })
        };
        let close = {
            let (f, start) = (f.clone(), start.clone());
            tokio::spawn(async move {
                start.wait().await;
                f.close().await
            })
        };
        // Both are held until both are in.
        let (send, close) = (send.await.unwrap(), close.await.unwrap());
        assert_ne!(send.is_ok(), close.is_ok());
        won[usize::from(close.is_ok())] += 1;
    }
    assert_eq!(won.iter().sum::<i32>(), 100);
}
