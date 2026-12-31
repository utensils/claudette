//! `session: <step>` goes on in an earlier chat, or begins with everything.

use super::*;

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
    let result = ended(1, "");
    let ends = f.command_ends(&run, "failed", &result);
    let sleeps = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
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
