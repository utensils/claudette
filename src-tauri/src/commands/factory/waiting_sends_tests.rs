//! Prompts that wait for a bot editing files in the workspace.

use claudette::factory::waiting_sends as waiting;

use super::*;
use crate::commands::factory::stall::watch_silence;
use crate::commands::factory::waiting_sends::try_all_now;

const LIMIT: Duration = Duration::from_secs(20);

/// Only the test tries again.
fn by_hand(fake: &FakeHost) {
    *FactoryHost::runtime(fake).busy_retry.lock().unwrap() = Duration::from_secs(3600);
}

fn hold(fake: &FakeHost, workspace: &str) {
    let mut held = fake.busy_workspaces.lock().unwrap();
    held.insert(workspace.into());
}

fn release(fake: &FakeHost) {
    *fake.busy_sends.lock().unwrap() = 0;
    fake.busy_workspaces.lock().unwrap().clear();
}

fn sends(fake: &FakeHost, session: &str) -> usize {
    fake.count(|c| matches!(c, Call::Send { session: s, .. } if s == session))
}

/// A worker whose brief met a bot, and still waits.
async fn put_off(f: &Fx) -> SpawnedRun {
    by_hand(&f.fake);
    *f.fake.busy_sends.lock().unwrap() = 1;
    let task = f.task("t");
    let spawned = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    hold(&f.fake, &spawned.workspace_id);
    assert_eq!(sends(&f.fake, &spawned.chat_session_id), 1, "refused");
    assert_eq!(f.run(&spawned.run.id).status, RunStatus::Running);
    spawned
}

fn waits(f: &Fx, run: &str) -> bool {
    waiting::waiting_runs(&f.db()).unwrap().contains(run)
}

/// While a bot edits files in one workspace, the other tasks, the other
/// factories and the time limits go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_workspace_holds_up_nothing_else() {
    let f = fx();
    let fake = FakeHost::new_auto(&f.path);
    let host = fake.host();
    by_hand(&fake);
    let db = f.db();
    db.insert_workspace(&workspace("held")).unwrap();
    db.insert_workspace(&workspace("lead2")).unwrap();
    let held = f.task("held");
    fstate::attach_workspace(&db, &held.id, "held").unwrap();
    let free = f.task("free");
    let lead = db.default_session_id_for_workspace("lead2").unwrap();
    let other = NewFactory {
        repository_id: "r1".into(),
        lead_workspace_id: "lead2".into(),
        lead_session_id: lead,
        name: "Other".into(),
        goal: "g".into(),
        recipe: default_recipe(),
        permissions: FactoryPermissions::default(),
        max_workers: 1,
        budget_usd: None,
        delivery_mode: None,
        integration_branch: None,
    };
    let other = fstate::create_factory(&db, other).unwrap();
    let new = NewTask {
        factory_id: other.id.clone(),
        title: "elsewhere".into(),
        spec: "s".into(),
        ..Default::default()
    };
    let elsewhere = fstate::create_task(&db, new).unwrap();
    hold(&fake, "held");

    let run_of = |task: &str| runs::list_runs_for_task(&f.db(), task).unwrap().pop();
    let tick = |at| tokio::time::timeout(LIMIT, supervisor::tick(&host, at));
    tick(chrono::Utc::now()).await.expect("the pass ends");
    let waiting = run_of(&held.id).expect("started");
    assert_eq!(waiting.status, RunStatus::Running);
    assert!(waits(&f, &waiting.id));
    for task in [&free.id, &elsewhere.id] {
        let run = run_of(task).expect("started");
        let session = run.chat_session_id.unwrap();
        assert!(fake.live.lock().unwrap()[&session].busy, "{task} works");
        assert!(!waits(&f, &run.id));
    }
    // Its own time limit ends it, and the bot is still not done.
    let later = chrono::Utc::now() + chrono::Duration::days(2);
    tick(later).await.expect("the pass ends");
    let over = f.run(&waiting.id);
    assert_eq!(over.status, RunStatus::TimedOut);
    let session = over.chat_session_id.unwrap();
    let before = sends(&fake, &session);
    release(&fake);
    try_all_now(&host).await;
    assert_eq!(sends(&fake, &session), before, "nothing after its end");
}

/// Sent once when the bot is done, however many look at the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_prompt_that_waited_is_sent_exactly_once() {
    let f = fx();
    let worker = put_off(&f).await;
    let session = &worker.chat_session_id;
    try_all_now(&f.host).await;
    assert_eq!(sends(&f.fake, session), 2, "refused again");
    assert!(waits(&f, &worker.run.id));
    release(&f.fake);
    *f.fake.send_delay.lock().unwrap() = Duration::from_millis(50);
    // A second app on the database has locks of its own.
    let other = FakeHost::new(&f.path);
    let hosts = [&f.host, &other.host(), &f.host, &other.host()].map(Clone::clone);
    let tries = hosts.map(|host| tokio::spawn(async move { try_all_now(&host).await }));
    for one in tries {
        one.await.unwrap();
    }
    try_all_now(&f.host).await;
    let all = sends(&f.fake, session) + sends(&other, session);
    assert_eq!(all, 3, "twice refused, once taken");
    let (first, last) = (f.sends_to(session)[0].clone(), {
        let mut sent = f.sends_to(session);
        sent.extend(
            other
                .sends()
                .into_iter()
                .filter(|s| &s.0 == session)
                .map(|(_, p, s)| (p, s)),
        );
        sent.pop().unwrap()
    });
    assert_eq!(first, last, "the same prompt, sent the same way");
    assert!(!waits(&f, &worker.run.id));
}

#[tokio::test]
async fn a_prompt_that_waits_survives_a_restart() {
    let f = fx();
    let worker = put_off(&f).await;
    let session = &worker.chat_session_id;
    let fake = FakeHost::new(&f.path);
    by_hand(&fake);
    hold(&fake, &worker.workspace_id);
    let host = fake.host();
    let later = chrono::Utc::now() + chrono::Duration::minutes(5);
    supervisor::startup(&host, later).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    assert!(
        FactoryHost::runtime(&*fake)
            .retrying
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    try_all_now(&host).await;
    release(&fake);
    try_all_now(&host).await;
    try_all_now(&host).await;
    assert_eq!(sends(&fake, session), 2, "refused once, then taken");
    assert_eq!(fake.sends()[1].1, f.sends_to(session)[0].0);
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
}

/// Nobody knows whether it went out, so it is not sent again: the run fails.
#[tokio::test]
async fn a_restart_in_the_middle_of_the_send_fails_the_run() {
    let f = fx();
    let worker = put_off(&f).await;
    let next = waiting::due(&f.db()).unwrap().remove(0);
    assert!(waiting::claim(&f.db(), next.id).unwrap());
    let fake = FakeHost::new(&f.path);
    let host = fake.host();
    let later = chrono::Utc::now() + chrono::Duration::minutes(5);
    supervisor::startup(&host, later).await;
    try_all_now(&host).await;
    let run = f.run(&worker.run.id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.error.as_deref(), Some(runs::SESSION_GONE));
    assert_eq!(sends(&fake, &worker.chat_session_id), 0);
}

#[tokio::test]
async fn a_run_stopped_while_it_waits_gets_nothing() {
    let f = fx();
    let worker = put_off(&f).await;
    let stop = stop_run_with(&f.host, &worker.run.id, None);
    let stopped = tokio::time::timeout(LIMIT, stop).await.expect("at once");
    assert!(stopped.unwrap().newly_settled);
    release(&f.fake);
    try_all_now(&f.host).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Stopped);
    assert_eq!(sends(&f.fake, &worker.chat_session_id), 1);
}

/// Its session is not live, says nothing, and may end a turn of the owner's.
#[tokio::test]
async fn a_run_that_waits_is_neither_silent_nor_failed() {
    let f = fx();
    let worker = put_off(&f).await;
    let (run, session) = (&worker.run.id, &worker.chat_session_id);
    let later = chrono::Utc::now() + chrono::Duration::minutes(50);
    supervisor::reconcile_now(&f.host, later).await.unwrap();
    watch_silence(&f.host, later).await.unwrap();
    on_turn_end_with(&f.host, session, OK).await;
    let failed = TurnEnd {
        completed_ok: false,
        ..OK
    };
    on_turn_end_with(&f.host, session, failed).await;
    assert_eq!(f.run(run).status, RunStatus::Running);
    let silent = |f: &Fx| {
        let events = f.db().list_factory_events(&f.factory.id).unwrap();
        events
            .iter()
            .filter(|e| e.body.contains("gone silent"))
            .count()
    };
    assert_eq!(silent(&f), 0);
    assert_eq!(sends(&f.fake, session), 1, "no reminder either");

    // Once it has its brief all of that counts again.
    release(&f.fake);
    try_all_now(&f.host).await;
    watch_silence(&f.host, later).await.unwrap();
    assert_eq!(silent(&f), 1);
    f.fake.set_idle(session);
    on_turn_end_with(&f.host, session, OK).await;
    assert_eq!(sends(&f.fake, session), 3, "reminded");
}

#[tokio::test]
async fn a_prompt_waits_for_another_turn_in_its_session() {
    let f = fx();
    let worker = put_off(&f).await;
    let session = &worker.chat_session_id;
    release(&f.fake);
    let busy = SessionLiveness {
        busy: true,
        ..Default::default()
    };
    let asking = SessionLiveness {
        needs_attention: true,
        ..Default::default()
    };
    for live in [busy, asking] {
        f.fake.set_live(session, live);
        try_all_now(&f.host).await;
        assert_eq!(sends(&f.fake, session), 1);
    }
    f.fake.set_idle(session);
    try_all_now(&f.host).await;
    assert_eq!(sends(&f.fake, session), 2);
}

/// Nobody waits for the answer of this send, so the run says that it failed.
#[tokio::test]
async fn a_prompt_that_cannot_be_sent_later_fails_its_run() {
    let f = fx();
    let worker = put_off(&f).await;
    release(&f.fake);
    f.fake.fail.lock().unwrap().insert("send");
    try_all_now(&f.host).await;
    let run = f.run(&worker.run.id);
    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.error.unwrap().contains("backend unreachable"));
    assert_eq!(f.settles(&worker.run.id), 1);
    assert_eq!(f.leases(), 0);
}

/// The reminder is claimed once, so one that meets a bot must not get lost.
#[tokio::test]
async fn a_reminder_waits_too_and_later_prompts_queue_behind_it() {
    let f = fx();
    by_hand(&f.fake);
    let (_, worker) = f.spawned("t").await;
    let session = &worker.chat_session_id;
    f.fake.set_idle(session);
    hold(&f.fake, &worker.workspace_id);
    on_turn_end_with(&f.host, session, OK).await;
    on_turn_end_with(&f.host, session, OK).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    release(&f.fake);
    // The workspace is free, but the reminder is first.
    let spec = send_spec_for_run(&worker.run);
    send_checked(&f.host, &worker.run, session, "next", &spec)
        .await
        .unwrap();
    assert_eq!(sends(&f.fake, session), 2);
    for _ in 0..2 {
        try_all_now(&f.host).await;
        f.fake.set_idle(session);
    }
    let sent = f.sends_to(session);
    assert_eq!(sent.len(), 4);
    assert_eq!(sent[1], sent[2]);
    assert_eq!(sent[3].0, "next");
}

/// A round whose reviewers met a bot, by agent.
async fn reviews_put_off(f: &Fx, agents: &[&str], fallback: &[&str]) -> Vec<SpawnedRun> {
    by_hand(&f.fake);
    let task = review_ready(f, agents, Some("claude"), fallback).await;
    *f.fake.busy_sends.lock().unwrap() = agents.len() as u32;
    let reviews = review(f, &task).await.unwrap();
    assert_eq!(reviews.len(), agents.len());
    assert!(reviews.iter().all(|r| waits(f, &r.run.id)));
    for agent in agents {
        f.fake
            .send_fails_for
            .lock()
            .unwrap()
            .insert((*agent).into());
    }
    reviews
}

/// D36 holds for a first prompt that waited too.
#[tokio::test]
async fn a_review_that_waited_and_cannot_be_sent_goes_to_its_fallback() {
    let f = fx();
    let review = reviews_put_off(&f, &["codex"], &["claude"]).await.remove(0);
    try_all_now(&f.host).await;
    let run = f.run(&review.run.id);
    assert_eq!(run.status, RunStatus::Running, "{:?}", run.error);
    assert_eq!(run.backend_id.as_deref(), Some("claude"));
    let session = run.chat_session_id.unwrap();
    assert_ne!(session, review.chat_session_id);
    let archived =
        |c: &Call| matches!(c, Call::Archive { session } if *session == review.chat_session_id);
    assert_eq!(f.fake.count(archived), 1);
    // It waits for the next pass, also across a restart.
    assert!(waits(&f, &run.id));
    let later = chrono::Utc::now() + chrono::Duration::minutes(5);
    supervisor::startup(&f.host, later).await;
    try_all_now(&f.host).await;
    try_all_now(&f.host).await;
    let sent = f.sends_to(&session);
    assert_eq!(sent.len(), 1, "once");
    assert_eq!(sent[0].1.backend_id.as_deref(), Some("claude"));
    assert_eq!(sent[0].1.permission, "review");
    assert!(sent[0].0.contains("## "), "the brief: {}", sent[0].0);
    assert_eq!(f.run(&run.id).status, RunStatus::Running);
}

/// The fallback is tried once, and without a usable one the run fails.
#[tokio::test]
async fn a_review_that_waited_fails_when_its_fallback_does() {
    for (fallback, broken) in [(&["claude"][..], true), (&[][..], false)] {
        let f = fx();
        let review = reviews_put_off(&f, &["codex"], fallback).await.remove(0);
        if broken {
            f.fake
                .send_fails_for
                .lock()
                .unwrap()
                .insert("claude".into());
        }
        for _ in 0..3 {
            try_all_now(&f.host).await;
        }
        let run = f.run(&review.run.id);
        assert_eq!(run.status, RunStatus::Failed);
        assert!(run.error.unwrap().contains("backend unreachable"));
        assert_eq!(f.settles(&review.run.id), 1);
    }
}

/// Both reviewers are tried at the same moment, and there is one fallback.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_reviews_that_waited_never_take_the_same_fallback() {
    for _ in 0..10 {
        let f = fx();
        let reviews = reviews_put_off(&f, &["codex", "antigravity"], &["claude"]).await;
        try_all_now(&f.host).await;
        let runs: Vec<_> = reviews.iter().map(|r| f.run(&r.run.id)).collect();
        let with = |status| runs.iter().filter(|r| r.status == status).count();
        assert_eq!((with(RunStatus::Running), with(RunStatus::Failed)), (1, 1));
    }
}

/// The run that merges the reports has a fallback too.
#[tokio::test]
async fn a_merge_that_waited_and_cannot_be_sent_goes_to_its_fallback() {
    let f = fx();
    by_hand(&f.fake);
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["gemini"]).await;
    let reviews = review(&f, &task).await.unwrap();
    hold(&f.fake, &reviews[0].workspace_id);
    for r in &reviews {
        let report = reviewer_report("approve", "ok");
        submit_report_with(&f.host, &r.chat_session_id, report).unwrap();
    }
    let merge = || runs_of(&f, RoleKind::MergeReview).pop();
    wait_until("the merge waits", || {
        merge().is_some_and(|m| waits(&f, &m.id))
    })
    .await;
    release(&f.fake);
    f.fake
        .send_fails_for
        .lock()
        .unwrap()
        .insert("claude".into());
    try_all_now(&f.host).await;
    try_all_now(&f.host).await;
    let run = merge().unwrap();
    assert_eq!(run.status, RunStatus::Running, "{:?}", run.error);
    assert_eq!(run.backend_id.as_deref(), Some("gemini"));
    assert_eq!(f.sends_to(&run.chat_session_id.unwrap()).len(), 1);
}

/// Run `then` at the end of each send, while the prompt is still claimed.
fn during_sends(fake: &FakeHost, then: crate::commands::factory::host::fake::Hook) {
    *fake.on_send.lock().unwrap() = Some(then);
}

/// A pass of the supervisor in the middle of a retry.
#[tokio::test]
async fn a_run_is_not_silent_while_its_prompt_is_sent() {
    for accepted in [false, true] {
        let f = fx();
        let worker = put_off(&f).await;
        let later = chrono::Utc::now() + chrono::Duration::minutes(50);
        if accepted {
            release(&f.fake);
        }
        let looked = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let look = looked.clone();
        during_sends(
            &f.fake,
            Arc::new(move |host: Host| {
                let look = look.clone();
                Box::pin(async move {
                    watch_silence(&host, later).await.unwrap();
                    look.store(true, std::sync::atomic::Ordering::SeqCst);
                })
            }),
        );
        try_all_now(&f.host).await;
        assert!(looked.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(waits(&f, &worker.run.id), !accepted);
        let events = f.db().list_factory_events(&f.factory.id).unwrap();
        assert!(!events.iter().any(|e| e.body.contains("gone silent")));
    }
}

/// The first write after a send fails.
fn break_the_write(f: &Fx) {
    let fake = f.fake.clone();
    during_sends(
        &f.fake,
        Arc::new(move |_| {
            fake.fail_db_open_in(1);
            Box::pin(async {})
        }),
    );
}

#[tokio::test]
async fn a_send_whose_end_cannot_be_written_is_written_later() {
    let claimed = |f: &Fx, run: &str| {
        !waits(f, run)
            && waiting::waiting_or_sending_runs(&f.db())
                .unwrap()
                .contains(run)
    };
    // Refused: it waits on, and goes out once.
    let f = fx();
    let worker = put_off(&f).await;
    let (run, session) = (&worker.run.id, &worker.chat_session_id);
    break_the_write(&f);
    try_all_now(&f.host).await;
    assert!(claimed(&f, run));
    *f.fake.on_send.lock().unwrap() = None;
    try_all_now(&f.host).await;
    assert!(waits(&f, run), "tried again, and refused again");
    assert_eq!(sends(&f.fake, session), 3);
    // Taken: never sent again, and the next prompt gets its turn.
    release(&f.fake);
    break_the_write(&f);
    try_all_now(&f.host).await;
    assert!(claimed(&f, run));
    assert_eq!(sends(&f.fake, session), 4);
    *f.fake.on_send.lock().unwrap() = None;
    let spec = send_spec_for_run(&worker.run);
    send_checked(&f.host, &worker.run, session, "next", &spec)
        .await
        .unwrap();
    f.fake.set_idle(session);
    for _ in 0..3 {
        try_all_now(&f.host).await;
    }
    let sent = f.sends_to(session);
    assert_eq!(sent.len(), 5);
    assert_eq!(sent[4].0, "next");
    assert!(!claimed(&f, run) && !waits(&f, run));
    // Failed: the run says so, once.
    let f = fx();
    let worker = put_off(&f).await;
    release(&f.fake);
    f.fake.fail.lock().unwrap().insert("send");
    break_the_write(&f);
    try_all_now(&f.host).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    try_all_now(&f.host).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Failed);
    assert_eq!(f.settles(&worker.run.id), 1);
}

/// Another prompt waits, and one was being sent when the app ended.
#[tokio::test]
async fn a_recovery_that_fails_is_tried_again_before_anything_is_sent() {
    let f = fx();
    let left = put_off(&f).await;
    let next = waiting::due(&f.db()).unwrap().remove(0);
    assert!(waiting::claim(&f.db(), next.id).unwrap());
    *f.fake.busy_sends.lock().unwrap() = 1;
    let (_, waits_on) = f.spawned("other").await;
    let session = &waits_on.chat_session_id;

    let fake = FakeHost::new(&f.path);
    by_hand(&fake);
    let host = fake.host();
    let later = chrono::Utc::now() + chrono::Duration::minutes(5);
    fake.fail_db_open_in(1);
    supervisor::startup(&host, later).await;
    assert_eq!(f.run(&left.run.id).status, RunStatus::Running, "not known");
    fake.fail_db_open_in(1);
    try_all_now(&host).await;
    assert_eq!(fake.sends().len(), 0, "nothing goes out before it");
    supervisor::tick(&host, later).await;
    let run = f.run(&left.run.id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.error.as_deref(), Some(runs::SESSION_GONE));
    try_all_now(&host).await;
    assert_eq!(sends(&fake, session), 1);
    assert_eq!(sends(&fake, &left.chat_session_id), 0);
}

/// The supervisor starts, and ticks, while this process sends a prompt.
#[tokio::test]
async fn a_recovery_never_takes_a_claim_of_this_process() {
    let f = fx();
    let worker = put_off(&f).await;
    during_sends(
        &f.fake,
        Arc::new(|host: Host| {
            Box::pin(async move {
                supervisor::startup(&host, chrono::Utc::now()).await;
                supervisor::tick(&host, chrono::Utc::now()).await;
            })
        }),
    );
    try_all_now(&f.host).await;
    assert!(waits(&f, &worker.run.id), "refused, and it still waits");
    *f.fake.on_send.lock().unwrap() = None;
    release(&f.fake);
    try_all_now(&f.host).await;
    assert_eq!(sends(&f.fake, &worker.chat_session_id), 3);
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
}
