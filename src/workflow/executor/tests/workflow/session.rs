//! `session: <step>` goes on in an earlier chat, or begins with everything.

use super::*;
use crate::agent_host::SessionLiveness;

/// The builder built something, and the checks failed: `fix` is next.
async fn fixing(before: impl AsyncFnOnce(&Fixture, &str)) -> (Fixture, String, String) {
    let f = Fixture::with_git();
    let run = f.building().await;
    let built = session(&f.latest(&run, "builder")).to_string();
    f.write_file("app.txt", "two\n");
    f.reports(&run, "builder", &worked("completed")).await;
    before(&f, &run).await;
    f.command_ends(&run, "failed", &ended(1, "")).await;
    (f, run, built)
}

fn is_whole(prompt: &str) -> bool {
    prompt.starts_with("You are builder.") && prompt.contains("Add a dark mode")
}

#[tokio::test]
async fn a_step_goes_on_in_the_chat_it_names() {
    let (f, run, built) = fixing(async |_, _| {}).await;
    let fix = f.latest(&run, "builder");
    assert_eq!((fix.step.as_str(), fix.status), ("fix", A::Running));
    assert_eq!(session(&fix), built);
    assert_eq!(f.created(), 2, "the planner's and the builder's");
    let (to, prompt, spec) = f.last_send();
    assert_eq!((to, spec.permission.as_str()), (built.clone(), "standard"));
    assert!(!is_whole(&prompt), "{prompt}");
    assert!(prompt.starts_with("## The workflow goes on"));
    // A time limit of its own.
    assert!(fix.deadline.is_some());
    f.write_file("app.txt", "three\n");
    f.reports(&run, "builder", &worked("completed")).await;
    assert_eq!(f.latest(&run, "builder").status, A::Finished);
}

#[tokio::test]
async fn a_closed_chat_is_replaced_by_one_with_everything() {
    let (f, run, built) = fixing(async |f, run| {
        let built = session(&f.latest(run, "builder")).to_string();
        f.host.archive_session(&built).await.unwrap();
    })
    .await;
    let fix = f.latest(&run, "builder");
    assert_ne!(session(&fix), built);
    let prompt = f.last_send().1;
    assert!(is_whole(&prompt), "{prompt}");
    assert!(prompt.contains("1. Add a switch."), "the plan");
    assert!(prompt.contains("make check"), "what failed");
}

#[tokio::test]
async fn a_deleted_chat_is_replaced_too() {
    let (f, run, built) = fixing(async |f, _| {
        f.db()
            .execute_batch(
                "DELETE FROM chat_sessions WHERE id IN
                 (SELECT chat_session_id FROM workflow_run_agents WHERE step = 'build')",
            )
            .unwrap();
    })
    .await;
    assert_ne!(session(&f.latest(&run, "builder")), built);
    assert!(is_whole(&f.last_send().1));
}

#[tokio::test]
async fn another_bot_begins_in_its_own_chat() {
    let f = Fixture::with_git();
    let mut steps = steps();
    steps["fix"]["use"] = json!(["fixer"]);
    let mut bots = cast();
    let fixer = copy("fixer", AnswerFormat::Worker, BotPermission::Standard);
    bots.insert("fixer".into(), fixer);
    let run = f.start(&workflow("build", steps), &bots).await;
    f.reports(&run, "builder", &worked("completed")).await;
    f.command_ends(&run, "failed", &ended(1, "")).await;
    assert_ne!(
        session(&f.latest(&run, "fixer")),
        session(&f.latest(&run, "builder"))
    );
    assert!(f.last_send().1.starts_with("You are fixer."));
}

/// The chat itself may be what is wrong.
#[tokio::test]
async fn a_try_that_failed_in_the_chat_is_repeated_in_a_new_one() {
    let (f, run, built) = fixing(async |_, _| {}).await;
    f.host.set_idle(&built);
    let failed = TurnEnd {
        completed_ok: false,
        ..OK
    };
    f.executor.on_turn_end(&built, failed).await;
    let again = f.latest(&run, "builder");
    assert_eq!((again.attempt, again.status), (2, A::Running));
    assert_ne!(session(&again), built);
    assert!(is_whole(&f.last_send().1));
}

/// Its live agent could keep what it was allowed for a while.
#[tokio::test]
async fn a_chat_with_more_access_than_the_step_gives_is_not_used() {
    let f = Fixture::with_git();
    let mut steps = steps();
    steps["fix"]["access"] = json!("read");
    steps["fix"]["report"] = json!("worker");
    let run = f.start(&workflow("build", steps), &cast()).await;
    let built = session(&f.latest(&run, "builder")).to_string();
    f.reports(&run, "builder", &worked("completed")).await;
    f.command_ends(&run, "failed", &ended(1, "")).await;
    assert_ne!(session(&f.latest(&run, "builder")), built);
    assert_eq!(f.last_send().2.permission, "readonly");
}

/// A chat with a history is not one an unused tab may be closed for.
#[tokio::test]
async fn a_chat_that_goes_on_is_never_archived() {
    let f = Fixture::with_git();
    let run = f.building().await;
    let built = session(&f.latest(&run, "builder")).to_string();
    f.reports(&run, "builder", &worked("completed")).await;
    // The workspace falls asleep between the look and the send.
    let path = f.path.clone();
    let lock = f.host.session_locks().send_lock(&built);
    let sending = lock.lock().await;
    let nobody = Arc::strong_count(&lock);
    let result = ended(1, "");
    let ends = f.command_ends(&run, "failed", &result);
    let sleeps = async {
        // Whoever wants the lock has a copy of it.
        until("the send", || Arc::strong_count(&lock) > nobody).await;
        let db = Database::open(&path).unwrap();
        db.set_workspace_sleeping("w1", true).unwrap();
        drop(sending);
    };
    futures::join!(ends, sleeps);
    let archived = |c: &Call| matches!(c, Call::Archive { .. });
    assert!(!f.host.calls().iter().any(archived));
    assert!(f.db().get_chat_session(&built).unwrap().is_some());
}

/// After a restart the agent goes on where it was, told what it was told.
#[tokio::test]
async fn a_restart_keeps_the_chat_that_goes_on() {
    let (mut f, run, built) = fixing(async |_, _| {}).await;
    let db = f.db();
    let mut said = make_chat_msg(&db, "said", "w1", ChatRole::User, "the task");
    said.chat_session_id = built.clone();
    db.insert_chat_message(&said).unwrap();
    f.restart();
    f.executor.startup().await.unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    f.step_on(&run).await;
    assert_eq!(session(&f.latest(&run, "builder")), built);
    let sends = f.sends();
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].0, built);
    let again = &sends[0].1;
    assert!(again.starts_with("Claudette closed before"), "{again}");
    assert!(again.contains("## The workflow goes on"));
    assert!(!is_whole(again));
}

// ----- somebody is at work in the chat -----

const BUSY: SessionLiveness = SessionLiveness {
    busy: true,
    needs_attention: false,
    background: false,
    steerable: false,
    remote_control: false,
};

const FAILED: TurnEnd = TurnEnd {
    completed_ok: false,
    ..OK
};

/// `look`, a command, and `again` in the chat of `look`. No bot edits.
fn reading(session: bool) -> Workflow {
    let mut again = json!({"type": "agents", "stage": "in_flight", "use": ["planner"],
                           "report": "plan", "on": {"ready": "done"}});
    if session {
        again["session"] = json!("look");
    }
    workflow(
        "look",
        json!({
            "look": {"type": "agents", "stage": "in_flight", "use": ["planner"],
                     "report": "plan", "on": {"ready": "checks"}},
            "checks": {"type": "command", "stage": "in_flight", "run": ["make"],
                       "needs_approval": false, "on": {"passed": "again", "failed": "again"}},
            "again": again,
            "done": {"type": "end", "stage": "done"},
        }),
    )
}

impl Fixture {
    fn waiting_for(&self, run: &str) -> Option<String> {
        self.db()
            .get_workflow_run(run)
            .unwrap()
            .unwrap()
            .waiting_for
    }

    /// Up to the command after `look`, and the chat of that.
    async fn looked(&self, session: bool) -> (String, String) {
        let run = self.start(&reading(session), &cast()).await;
        let chat = super::session(&self.latest(&run, "planner")).to_string();
        self.reports(&run, "planner", &json!({"plan": "1."})).await;
        (run, chat)
    }
}

/// The owner wrote in the chat of a step that is over. Their turn ends in
/// peace, whether the next bot may edit or not, and the run says what it
/// waits for.
#[tokio::test]
async fn the_owners_turn_in_the_chat_is_waited_for() {
    for edits in [true, false] {
        let f = Fixture::with_git();
        let (run, chat) = if edits {
            let run = f.building().await;
            let chat = session(&f.latest(&run, "builder")).to_string();
            f.reports(&run, "builder", &worked("completed")).await;
            (run, chat)
        } else {
            f.looked(true).await
        };
        f.executor.on_turn_end(&chat, OK).await;
        f.executor.settle_turns(Utc::now()).await;
        let sent = f.sends().len();
        for at_work in [
            BUSY,
            SessionLiveness {
                needs_attention: true,
                ..Default::default()
            },
        ] {
            f.host.set_live(&chat, at_work);
            if at_work == BUSY {
                f.command_ends(&run, "failed", &ended(1, "")).await;
            }
            f.executor.settle_turns(Utc::now()).await;
            assert_eq!(f.stops(), [""; 0], "{edits}");
            assert_eq!(f.sends().len(), sent, "{edits}");
            assert_eq!(f.waiting_for(&run), Some(format!("chat:{chat}")));
        }
        f.host.set_idle(&chat);
        f.executor.turns().changed("w1");
        f.executor.settle_turns(Utc::now()).await;
        assert_eq!(f.sends().len(), sent + 1, "{edits}");
        assert_eq!(f.last_send().0, chat);
        assert_eq!(f.waiting_for(&run), None);
        assert_eq!(f.stops(), [""; 0]);
    }
}

/// Their message is on its way, and nothing is live yet.
#[tokio::test]
async fn a_turn_on_its_way_in_a_readers_chat_is_waited_for() {
    let f = Fixture::with_git();
    let (run, chat) = f.looked(true).await;
    let live = f.host.live_sessions();
    let starting = f.executor.turns().begin(&f.path, &chat, live).await;
    let starting = starting.unwrap();
    f.command_ends(&run, "passed", &ended(0, "")).await;
    assert_eq!(f.sends().len(), 1);
    assert_eq!(f.waiting_for(&run), Some(format!("chat:{chat}")));
    drop(starting);
    f.executor.settle_turns(Utc::now()).await;
    assert_eq!((f.sends().len(), f.waiting_for(&run)), (2, None));
}

/// The step begins in a new chat, so the old one is not its business.
#[tokio::test]
async fn a_turn_in_the_chat_of_an_earlier_step_is_not_stopped() {
    let f = Fixture::with_git();
    let (run, chat) = f.looked(false).await;
    f.host.set_live(&chat, BUSY);
    f.command_ends(&run, "passed", &ended(0, "")).await;
    assert_eq!(f.stops(), [""; 0]);
    assert_eq!(f.sends().len(), 2);
    assert_ne!(f.last_send().0, chat);
}

/// Unlike a try that gave nothing and still runs, whatever the visit.
#[tokio::test]
async fn a_try_that_never_ended_is_stopped_before_the_next() {
    for ended in [false, true] {
        let f = Fixture::with_git();
        let mut raw = serde_json::to_value(reading(false).definition()).unwrap();
        raw["defaults"] = json!({"failed": {"retry": 0, "then": "ask_owner"}});
        let workflow = Workflow::from_value(raw).unwrap();
        let run = f.start(&workflow, &cast()).await;
        let chat = session(&f.latest(&run, "planner")).to_string();
        let late = Utc::now() + chrono::Duration::days(2);
        f.executor.tick(late).await.unwrap();
        assert_eq!((f.status(&run), f.stops().len()), (R::NeedsOwner, 1));
        if ended {
            // What runs there now is the owner's.
            f.executor.on_turn_end(&chat, FAILED).await;
        }
        f.host.set_live(&chat, BUSY);
        f.owner_says(&run, "retry", None).await;
        assert_eq!(f.stops().len(), if ended { 1 } else { 2 });
        assert_eq!(f.sends().len(), 2);
    }
}

/// The report comes before the end of its turn, and the next step may be in
/// the same chat by then.
#[tokio::test]
async fn the_late_end_of_a_turn_says_nothing_about_the_next_step() {
    let f = Fixture::with_git();
    let run = f.start(&reading(true), &cast()).await;
    let chat = session(&f.latest(&run, "planner")).to_string();
    let began = std::time::Instant::now();
    let plan = json!({"plan": "1."});
    f.executor.submit_report(&chat, &plan).await.unwrap();
    // It still talks. The command is quick.
    f.command_ends(&run, "passed", &ended(0, "")).await;
    assert_eq!(f.sends().len(), 1, "one turn at a time");
    assert_eq!(f.waiting_for(&run), Some(format!("chat:{chat}")));

    f.host.set_idle(&chat);
    let not_live = f.host.send_gate.lock().await;
    let late = async {
        until("the next send", || f.sends().len() == 2).await;
        // The next agent has the chat, and its turn is not live yet.
        let next = f.latest(&run, "planner");
        assert_eq!((next.step.as_str(), session(&next)), ("again", &*chat));
        assert!(f.host.session(&chat).await.unwrap().idle());
        let ends = async {
            f.executor.on_end_of_turn(&chat, began, FAILED).await;
            f.executor.on_end_of_turn(&chat, began, OK).await;
        };
        // Anything they send would wait at the gate.
        let ends = tokio::time::timeout(Duration::from_secs(30), ends).await;
        ends.expect("they send nothing");
        drop(not_live);
    };
    futures::join!(f.step_on(&run), late);
    f.executor.on_end_of_turn(&chat, began, FAILED).await;
    let again = f.latest(&run, "planner");
    assert_eq!(
        (again.step.as_str(), again.attempt, again.status),
        ("again", 1, A::Running)
    );
    assert_eq!(f.sends().len(), 2, "no reminder and no second try");

    // Its own turn counts.
    f.host.set_idle(&chat);
    f.executor.on_turn_end(&chat, FAILED).await;
    assert_eq!(f.latest(&run, "planner").attempt, 2);
}

/// `look` could only read, but `fix` was in its chat since.
#[tokio::test]
async fn a_chat_that_somebody_edited_from_since_is_not_used_to_read() {
    let f = Fixture::with_git();
    let step = |access: &str, next: &str| {
        json!({"type": "agents", "stage": "in_flight", "use": ["builder"], "access": access,
               "report": "worker", "session": "look", "on": {"completed": next}})
    };
    let mut look = step("read", "fix");
    look.as_object_mut().unwrap().remove("session");
    let steps = json!({
        "look": look, "fix": step("write", "again"), "again": step("read", "done"),
        "done": {"type": "end", "stage": "done"},
    });
    let run = f.start(&workflow("look", steps), &cast()).await;
    let looked = f.last_send().0;
    f.reports(&run, "builder", &worked("completed")).await;
    let (chat, _, spec) = f.last_send();
    assert_eq!((&chat, spec.permission.as_str()), (&looked, "standard"));
    f.reports(&run, "builder", &worked("completed")).await;
    let (chat, prompt, spec) = f.last_send();
    assert_eq!(spec.permission, "readonly");
    assert_ne!(chat, looked);
    assert!(is_whole(&prompt));
}

/// It is closed after the bot was given it, and before anything is sent.
#[tokio::test]
async fn a_chat_that_closes_right_before_the_send_gets_nothing() {
    let f = Fixture::with_git();
    let (run, chat) = f.looked(true).await;
    let lock = f.host.session_locks().send_lock(&chat);
    let sending = lock.lock().await;
    let nobody = Arc::strong_count(&lock);
    let result = ended(0, "");
    let ends = f.command_ends(&run, "passed", &result);
    let closes = async {
        // Whoever wants the lock has a copy of it.
        until("the send", || Arc::strong_count(&lock) > nobody).await;
        f.db().archive_chat_session_only(&chat).unwrap();
        drop(sending);
    };
    futures::join!(ends, closes);
    assert_eq!(f.sends().len(), 1);
    f.step_on(&run).await;
    assert_ne!(f.last_send().0, chat);
    assert_eq!(f.sends().len(), 2);
}

// ----- a person's turn while a bot waits -----

/// The first try failed in a chat with Remote Control on, so the second waits.
#[tokio::test]
async fn the_owners_turn_in_the_chat_of_a_failed_try_is_not_stopped() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let chat = session(&f.latest(&run, "builder")).to_string();
    let remote = SessionLiveness {
        remote_control: true,
        ..Default::default()
    };
    f.host.set_live(&chat, remote);
    f.executor.on_turn_end(&chat, FAILED).await;
    let second = f.latest(&run, "builder");
    assert_eq!((second.attempt, second.chat_session_id), (2, None));
    let waits = Some(format!("remote_control:{chat}"));
    assert_eq!(f.waiting_for(&run), waits);

    let theirs = SessionLiveness {
        busy: true,
        ..remote
    };
    f.host.set_live(&chat, theirs);
    f.step_on(&run).await;
    assert_eq!(f.stops(), [""; 0]);
    assert!(f.host.session(&chat).await.unwrap().busy);
    assert_eq!(f.waiting_for(&run), Some(format!("chat:{chat}")));
    assert_eq!(f.sends().len(), 1);
    f.host.set_idle(&chat);
    f.step_on(&run).await;
    assert_eq!((f.sends().len(), f.waiting_for(&run)), (2, None));
}

/// The app crashed with a bot at work, and the owner writes in its chat before
/// it goes on. Its time is up, and theirs is not.
#[tokio::test]
async fn a_time_limit_does_not_stop_the_owners_turn() {
    let mut f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let chat = session(&f.latest(&run, "builder")).to_string();
    f.restart();
    f.executor.startup().await.unwrap();
    f.host.set_live(&chat, BUSY);
    f.executor.tick(Utc::now()).await.unwrap();
    f.step_on(&run).await;
    assert_eq!(f.waiting_for(&run), Some(format!("chat:{chat}")));
    let late = Utc::now() + chrono::Duration::days(2);
    f.executor.tick(late).await.unwrap();
    let first = &f.agents(&run)[0];
    assert_eq!(first.error.as_deref(), Some(reason::TIME_LIMIT));
    f.step_on(&run).await;
    assert_eq!(f.stops(), [""; 0]);
    assert!(f.host.session(&chat).await.unwrap().busy);
}

/// Its first turn ended without a report, and it still works on the reminder.
#[tokio::test]
async fn a_bot_that_was_reminded_is_stopped_as_well() {
    let f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let chat = session(&f.latest(&run, "builder")).to_string();
    f.turn_ends(&chat).await;
    assert_eq!(f.sends().len(), 2, "the reminder");
    let late = Utc::now() + chrono::Duration::days(2);
    f.executor.tick(late).await.unwrap();
    assert_eq!(f.stops(), [chat.as_str()]);
    // That stop did not help, so the next try repeats it.
    f.host.set_live(&chat, BUSY);
    f.step_on(&run).await;
    assert_eq!(f.stops(), [chat.clone(), chat]);
    assert_eq!(f.sends().len(), 3);
}

/// One reader begins, and the other still waits for its chat.
#[tokio::test]
async fn a_run_waits_for_as_long_as_one_of_its_readers_does() {
    let f = Fixture::with_git();
    let mut raw = serde_json::to_value(reading(true).definition()).unwrap();
    for step in ["look", "again"] {
        raw["steps"][step]["use"] = json!(["planner", "second"]);
    }
    let mut bots = cast();
    let second = copy("second", AnswerFormat::Plan, BotPermission::Readonly);
    bots.insert("second".into(), second);
    let run = f.start(&Workflow::from_value(raw).unwrap(), &bots).await;
    let chat = session(&f.latest(&run, "planner")).to_string();
    for bot in ["planner", "second"] {
        f.reports(&run, bot, &json!({"plan": "1."})).await;
    }
    f.host.set_live(&chat, BUSY);
    f.command_ends(&run, "passed", &ended(0, "")).await;
    assert_eq!(f.sends().len(), 3, "the second goes on");
    assert_eq!(f.waiting_for(&run), Some(format!("chat:{chat}")));
    f.host.set_idle(&chat);
    f.step_on(&run).await;
    assert_eq!((f.sends().len(), f.waiting_for(&run)), (4, None));
}

/// A builder at work that did `before`. Then, if `restarted`, the app is gone,
/// and who works in the chat now is the owner.
async fn in_the_builders_chat(
    restarted: bool,
    before: impl AsyncFnOnce(&Fixture, &str),
) -> (Fixture, String, String) {
    let mut f = Fixture::with_git();
    let run = f.start(&only_build(), &cast()).await;
    let chat = session(&f.latest(&run, "builder")).to_string();
    f.write_file("app.txt", "two\n");
    before(&f, &chat).await;
    if restarted {
        f.restart();
        f.executor.startup().await.unwrap();
        f.host.set_live(&chat, BUSY);
        f.executor.tick(Utc::now()).await.unwrap();
    }
    (f, run, chat)
}

impl Fixture {
    /// Only the bot's own turn is stopped.
    async fn stopped_unless(&self, theirs: bool, chat: &str) {
        let stops = if theirs {
            vec![]
        } else {
            vec![chat.to_string()]
        };
        assert_eq!(self.stops(), stops, "theirs: {theirs}");
        assert_eq!(self.host.session(chat).await.unwrap().busy, theirs);
    }
}

#[tokio::test]
async fn a_stopped_run_does_not_stop_the_owners_turn() {
    for theirs in [false, true] {
        let (f, run, chat) = in_the_builders_chat(theirs, async |_, _| {}).await;
        f.executor.stop_run(&run).await.unwrap();
        assert_eq!(f.status(&run), R::Stopped);
        f.stopped_unless(theirs, &chat).await;
    }
}

#[tokio::test]
async fn a_commit_past_the_time_limit_waits_for_the_owners_turn() {
    for theirs in [false, true] {
        let (f, run, chat) = in_the_builders_chat(theirs, async |f, chat| {
            let report = worked("completed");
            f.executor.submit_report(chat, &report).await.unwrap();
            f.db()
                .execute_batch(
                    "UPDATE workflow_run_agents SET deadline = '2020-01-01T00:00:00+00:00'",
                )
                .unwrap();
        })
        .await;
        let base = f.head_sha();
        f.executor.drive(Some(&run)).await;
        f.stopped_unless(theirs, &chat).await;
        if theirs {
            assert_eq!((f.status(&run), f.head_sha()), (R::Running, base.clone()));
            f.turn_ends(&chat).await;
        }
        assert_eq!(f.status(&run), R::Done);
        assert_ne!(f.head_sha(), base);
    }
}

#[tokio::test]
async fn damaged_notes_do_not_stop_the_owners_turn() {
    for theirs in [false, true] {
        let (f, run, chat) = in_the_builders_chat(theirs, async |f, _| {
            f.db()
                .execute_batch("UPDATE workflow_run_agents SET extra_json = '{'")
                .unwrap();
        })
        .await;
        f.executor.drive(Some(&run)).await;
        assert!(matches!(f.why(&run), Why::CommitFailed { .. }));
        f.stopped_unless(theirs, &chat).await;
    }
}
