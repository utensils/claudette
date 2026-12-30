//! Stopping the factory runs a removed person started (#1210).

use claudette::factory::lead_hold::wakes_held;
use claudette::remote_access::{CallerContext, Role, scope::Scope};

use super::*;
use crate::remote_host::desktop_started_runs;
use claudette_server::host::RUN_METHODS;

/// The caller the relay cleans up as after a revoke.
fn cleanup_caller() -> CallerContext {
    let machine = Arc::new(Scope::Machine);
    let mut caller =
        CallerContext::relay_session("r", "laptop", Role::Owner, machine, "dev", "acct");
    caller.host_cleanup = true;
    caller
}

/// Kim prompted a worker's chat. When the owner then resumes the run, it goes
/// on in that chat, which removing Kim must not stop. An agent's resume, or
/// one by another guest, changes nothing.
#[tokio::test]
async fn a_run_the_owner_resumed_is_theirs() {
    use crate::commands::remote_work::{HOST, resume_run};
    use claudette::factory::starter::Starter;

    let guest = CallerContext::relay_session(
        "r",
        "laptop",
        Role::Owner,
        Arc::new(Scope::Machine),
        "dev",
        "bob",
    )
    .with_account_identity("fp-bob", None, false)
    .with_relay_origin(Some("https://relay.example.com".into()));
    let paired = CallerContext::paired_session("tablet", "Tablet", Role::Owner);
    for (caller, agent, theirs) in [
        (None, false, true),
        (Some(paired), false, true),
        (Some(guest), false, false),
        (None, true, false),
    ] {
        let f = fx();
        let (_, worker) = reviewed(&f).await;
        let chat = worker.chat_session_id.clone();
        // A paired device whose session has ended.
        let phone = Starter::PairedDevice {
            session_id: "phone".into(),
        };
        assert!(f.db().begin_remote_chat(HOST, &chat, &phone).unwrap());
        f.db().confirm_remote_chat(HOST, &chat, &phone).unwrap();
        let resume = resume_run(&f.host, fix_input(&worker));
        let resumed = match (&caller, agent) {
            (Some(caller), _) => as_remote_caller(caller, resume).await,
            (None, true) => {
                as_ipc_caller(&serde_json::json!({"caller_session_id": "x"}), resume).await
            }
            (None, false) => resume.await,
        };
        assert_eq!(resumed.unwrap().chat_session_id, chat);
        f.db()
            .request_work_stop(HOST, &claudette::remote_work::Work::Chat(chat), &phone)
            .unwrap();
        let stops = f.db().requested_stops(HOST).unwrap();
        assert_eq!(stops.is_empty(), theirs, "{caller:?} {agent}");
    }
}

/// The runs are read out of what the factory calls really return, so a
/// changed result shape fails here instead of leaving runs untracked.
#[tokio::test]
async fn the_started_runs_are_read_from_each_calls_result() {
    let f = fx();
    let (task, worker) = f.spawned("Add login").await;
    let worker_id = worker.run.id.clone();
    let one = serde_json::to_value(&worker).unwrap();
    for method in ["factory_run_spawn", "factory_run_resume"] {
        assert_eq!(
            desktop_started_runs(method, &one),
            std::slice::from_ref(&worker_id),
            "{method}"
        );
        assert!(RUN_METHODS.contains(&method));
    }
    assert!(RUN_METHODS.contains(&"factory_review_spawn"));
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    let input = SpawnReviewInput {
        factory_id: f.factory.id.clone(),
        task_id: task.id.clone(),
        ..Default::default()
    };
    let reviews = spawn_review_with(&f.host, input).await.unwrap();
    let ids: Vec<String> = reviews.iter().map(|r| r.run.id.clone()).collect();
    assert!(!ids.is_empty());
    let round = serde_json::to_value(&reviews).unwrap();
    assert_eq!(desktop_started_runs("factory_review_spawn", &round), ids);

    // Reading or stopping a run does not make it the caller's.
    for method in ["factory_run_stop", "factory_run_report", "factory_runs"] {
        assert!(desktop_started_runs(method, &one).is_empty(), "{method}");
        assert!(desktop_started_runs(method, &round).is_empty(), "{method}");
    }
}

/// The stop settles only the named run and stops its agent. It is not the
/// owner's: the lead's wakes are not held.
#[tokio::test]
async fn the_cleanup_stops_only_the_named_run_and_does_not_hold_the_lead() {
    let f = fx();
    let (_, theirs) = f.spawned("theirs").await;
    let (_, mine) = f.spawned("mine").await;
    let stop = stop_run_with(&f.host, &theirs.run.id, Some("no access".into()));
    let settled = as_remote_caller(&cleanup_caller(), stop).await.unwrap();
    assert!(settled.newly_settled);
    assert_eq!(f.run(&theirs.run.id).status, RunStatus::Stopped);
    assert_eq!(f.run(&mine.run.id).status, RunStatus::Running);
    assert_eq!(f.run(&f.lead_run.id).status, RunStatus::Running);
    assert!(!wakes_held(&f.db(), &f.factory.id).unwrap());

    // A run that already ended is left as it is.
    let stop = stop_run_with(&f.host, &theirs.run.id, Some("again".into()));
    let again = as_remote_caller(&cleanup_caller(), stop).await.unwrap();
    assert!(!again.newly_settled);
    assert_eq!(f.settles(&theirs.run.id), 1);
}

/// Cleanup stops a person's chats and runs at the same time. When a run's
/// own chat is stopped first, the run settles once, as stopped, and neither
/// stop counts as the owner's.
#[tokio::test]
async fn a_run_whose_chat_the_cleanup_also_stops_settles_once() {
    let f = fx();
    let (_, first) = f.spawned("chat first").await;
    let (_, both) = f.spawned("at once").await;
    let caller = cleanup_caller();
    let stop_run = |id: &str| {
        let (host, id) = (&f.host, id.to_string());
        async move { stop_run_with(host, &id, Some("no access".into())).await }
    };

    let chat = on_user_stop_with(&f.host, &first.chat_session_id);
    as_remote_caller(&caller, chat).await;
    assert_eq!(f.run(&first.run.id).status, RunStatus::Stopped);
    let run = as_remote_caller(&caller, stop_run(&first.run.id)).await;
    assert!(!run.unwrap().newly_settled);

    let (_, run) = tokio::join!(
        as_remote_caller(&caller, on_user_stop_with(&f.host, &both.chat_session_id)),
        as_remote_caller(&caller, stop_run(&both.run.id)),
    );
    run.unwrap();
    for id in [&first.run.id, &both.run.id] {
        assert_eq!(f.run(id).status, RunStatus::Stopped);
        assert_eq!(f.settles(id), 1);
    }
    assert!(!wakes_held(&f.db(), &f.factory.id).unwrap());
}

/// Only the stop of the agent fails: the call succeeds, and so does the next
/// one. So a removal has to look at the agent itself (`end_agent`).
#[tokio::test]
async fn a_stopped_run_does_not_say_that_its_agent_still_runs() {
    let f = fx();
    let (_, worker) = f.spawned("theirs").await;
    f.fake.fail.lock().unwrap().insert("stop");
    for newly_settled in [true, false] {
        let stop = stop_run_with(&f.host, &worker.run.id, None).await.unwrap();
        assert_eq!(stop.newly_settled, newly_settled);
        assert!(f.fake.live.lock().unwrap()[&worker.chat_session_id].busy);
    }
}

/// Every run a remote call plans is its caller's before anything of it
/// starts. When they were removed meanwhile, the run fails and no agent starts.
#[tokio::test]
async fn a_run_is_its_starters_before_it_starts() {
    use crate::commands::remote_work::HOST;
    use claudette::factory::starter::Starter;
    use claudette::remote_work::{NO_ACCESS_MESSAGE, PairedSessions, Work, starting_runs};

    let phone = || Starter::PairedDevice {
        session_id: "phone".into(),
    };
    let f = fx();
    let (task, worker) = starting_runs(HOST, phone(), f.spawned("Add login")).await;
    let theirs = |id: &str| {
        let work = Work::Run(id.into());
        f.db().request_work_stop(HOST, &work, &phone()).unwrap();
        f.db().requested_stops(HOST).unwrap().contains(&work)
    };
    assert!(theirs(&worker.run.id));
    let (_, owners) = f.spawned("The owner's").await;
    assert!(!theirs(&owners.run.id));

    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    // The phone is revoked.
    let mut held = PairedSessions {
        config: "server.toml".into(),
        session_ids: ["phone".to_string()].into(),
    };
    f.db().sync_paired_sessions(&held).unwrap();
    held.session_ids.clear();
    f.db().sync_paired_sessions(&held).unwrap();
    let sent = f.fake.live.lock().unwrap().len();
    let input = SpawnReviewInput {
        factory_id: f.factory.id.clone(),
        task_id: task.id.clone(),
        ..Default::default()
    };
    let review = starting_runs(HOST, phone(), spawn_review_with(&f.host, input)).await;
    assert_eq!(review.unwrap_err().message, NO_ACCESS_MESSAGE);
    assert_eq!(f.fake.live.lock().unwrap().len(), sent);
}

/// Kim resumes a run in the chat of the owner's worker, and the prompt does
/// not get there: also not later, after a bot was done in the workspace. Her
/// removal then leaves the owner's agent alone. When the message was saved,
/// her agent may have started, and is stopped.
#[tokio::test]
async fn a_run_that_never_had_its_prompt_is_nobodys() {
    use crate::commands::remote_work::HOST;
    use claudette::factory::starter::Starter;
    use claudette::remote_work::{Work, starting_runs};

    for (saved, waited) in [(false, false), (false, true), (true, false), (true, true)] {
        let f = fx();
        let (_, worker) = reviewed(&f).await;
        let chat = worker.chat_session_id.clone();
        let phone = Starter::PairedDevice {
            session_id: "phone".into(),
        };
        if waited {
            *f.fake.busy_sends.lock().unwrap() = 1;
        } else {
            f.fake.fail.lock().unwrap().insert("send");
        }
        let resume = resume_run_with(&f.host, fix_input(&worker));
        let resumed = starting_runs(HOST, phone.clone(), async {
            if saved && !waited {
                message_is_saved(&f, &chat);
            }
            resume.await
        })
        .await;
        assert_eq!(resumed.is_ok(), waited);
        if waited {
            f.fake.fail.lock().unwrap().insert("send");
            if saved {
                message_is_saved(&f, &chat);
            }
            crate::commands::factory::waiting_sends::try_all_now(&f.host).await;
        }
        let runs = f.db().list_factory_runs(&f.factory.id).unwrap();
        let run = runs
            .iter()
            .find(|r| r.chat_session_id.as_deref() == Some(&chat) && r.id != worker.run.id);
        let run = run.expect("the resumed run");
        assert_eq!(run.status, RunStatus::Failed, "{saved} {waited}");
        let work = Work::Run(run.id.clone());
        f.db().request_work_stop(HOST, &work, &phone).unwrap();
        let stops = f.db().requested_stops(HOST).unwrap();
        assert_eq!(stops.contains(&work), saved, "{saved} {waited}");
        assert!(f.fake.live.lock().unwrap().contains_key(&chat));
    }
}

/// The next send to `chat` saves its message, as the app does, and then fails.
fn message_is_saved(f: &Fx, chat: &str) {
    let chat = chat.to_string();
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let chat = chat.clone();
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            claudette::remote_work::saving(&db, &chat).unwrap();
        })
    }));
}
