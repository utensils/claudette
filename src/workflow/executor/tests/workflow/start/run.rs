//! A started run: one in a workspace, and made of its own copies.

use std::sync::mpsc;

use super::super::super::super::detail::active::active_runs;
use super::*;
use crate::workflow::store::StoreError;

/// Two app windows, or a double click. The second looks while the first has
/// written its run and not committed yet, so it can only find it by waiting
/// for the write lock before it looks.
#[test]
fn of_two_starts_at_once_on_two_connections_one_makes_a_run() {
    let f = Fixture::with_git();
    let (workflow, bots) = (only_build(), cast());
    let origin = WorkflowOrigin {
        source: WorkflowSource::App,
    };
    let (written, first_wrote) = mpsc::channel();
    let (trying, second_tries) = mpsc::channel();
    let (first, second) = std::thread::scope(|scope| {
        let (f, workflow, bots, origin) = (&f, &workflow, &bots, &origin);
        let second = scope.spawn(move || {
            let db = f.db();
            let run = f.new_run(workflow, bots, "c1");
            first_wrote.recv_timeout(Duration::from_secs(20)).unwrap();
            trying.send(()).unwrap();
            store::start_workflow_run(&db, &run, origin)
        });
        let db = f.db();
        let run = f.new_run(workflow, bots, "c1");
        let first = store::start_workflow_run_with(&db, &run, origin, |_| {
            written.send(()).unwrap();
            let wait = Duration::from_secs(20);
            second_tries.recv_timeout(wait).unwrap();
            // Time for the second to look, if it looked without the lock.
            std::thread::sleep(Duration::from_millis(300));
            Ok(())
        });
        (first.unwrap(), second.join().unwrap())
    });
    assert!(
        matches!(&second, Err(StoreError::RunActive { run }) if *run == first),
        "{second:?}"
    );
    assert_eq!(f.run_count(), 1);
}

#[tokio::test]
async fn of_two_starts_at_once_one_is_told_about_the_other() {
    let f = Fixture::ready();
    let start = f.typed("plan", agents_only());
    let (one, two) = tokio::join!(
        f.executor.start_workflow(start.clone()),
        f.executor.start_workflow(start)
    );
    let (started, refused): (Vec<_>, Vec<_>) = [one, two].into_iter().partition(Result::is_ok);
    assert_eq!((started.len(), f.run_count()), (1, 1));
    let Err(StartWorkflowError::Refused(found)) = &refused[0] else {
        panic!("{refused:?}");
    };
    assert_eq!(codes(&found.problems), BTreeSet::from([code::RUN_ACTIVE]));
}

/// If what goes with it cannot be saved, there is no run.
#[test]
fn a_run_is_saved_with_what_goes_with_it_or_not_at_all() {
    let f = Fixture::with_git();
    let (workflow, bots) = (only_build(), cast());
    let origin = WorkflowOrigin {
        source: WorkflowSource::App,
    };
    let run = f.new_run(&workflow, &bots, "c1");
    let fails = |_: &Database| Err(rusqlite::Error::InvalidQuery);
    assert!(store::start_workflow_run_with(&f.db(), &run, &origin, fails).is_err());
    assert_eq!(f.run_count(), 0);
}

#[tokio::test]
async fn editing_or_deleting_the_workflow_and_its_bots_changes_nothing_in_a_run() {
    let f = Fixture::ready();
    let run = f.started(f.typed("plan", agents_only())).await;
    let before = f.shown(&run).workflow.unwrap();
    assert_eq!(before.definition, definition("ship", "plan", agents_only()));

    let db = f.db();
    let other = definition(
        "ship",
        "plan",
        json!({
            "plan": {"type": "agents", "stage": "in_flight", "use": ["planner"],
                     "report": "plan", "on": {"ready": "done"}},
            "done": {"type": "end", "stage": "done"},
        }),
    );
    catalog::save(&db, "ship", Expected::Anything, &other).unwrap();
    let mut builder = text_bot("builder", AnswerFormat::Worker);
    builder.instructions.inline = Some("Do something else.".into());
    crate::bots::store::update(&db, "builder", builder, &|_| false).unwrap();
    crate::bots::store::delete(&db, "critic").unwrap();
    assert_eq!(f.shown(&run).workflow.as_ref(), Some(&before));

    f.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    f.owner_says(&run, "approve", None).await;
    let (_, prompt, spec) = f.last_send();
    assert!(prompt.contains("You are builder."), "{prompt}");
    assert_eq!(spec.permission, "standard");
    catalog::delete(&db, "ship", Expected::Anything).unwrap();
    f.write_file("app.txt", "two\n");
    // As the step spells it.
    f.reports(&run, "Builder", &worked("completed")).await;
    f.reports(&run, "critic", &reviewed(None)).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.shown(&run).workflow.unwrap(), before);
}

/// What a start with a check would save, once such a step can run.
#[tokio::test]
async fn the_owners_command_is_in_the_runs_copy_only_and_is_offered_again() {
    let f = Fixture::ready();
    let mut start = f.typed("plan", with_check());
    let bun = vec!["bun".to_string(), "test".into()];
    start.commands.insert("checks".into(), bun.clone());

    let refused = f.executor.start_workflow(start.clone()).await;
    assert!(refused.is_err());
    assert_eq!(f.remembered(), []);

    let (found, ready) = f.executor.check_workflow(&start).await.unwrap();
    // Typed by the owner, so there is nothing to approve.
    let left = codes(&found.problems);
    assert!(
        left.is_subset(&BTreeSet::from([code::STEP_NOT_SUPPORTED])),
        "{left:?}"
    );
    let own = vec!["make".to_string(), "check".into()];
    assert_eq!(found.check_commands.len(), 1);
    assert_eq!(found.check_commands[0].run, own);
    assert_eq!(found.check_commands[0].remembered, None);

    let run = f.executor.save_workflow(&start, ready.unwrap()).await;
    let in_run = f.shown(&run.unwrap()).workflow.unwrap().definition;
    let command = |def: &Definition| match &def.steps["checks"] {
        crate::workflow::format::Step::Command(step) => step.run.clone(),
        _ => unreachable!(),
    };
    assert_eq!(command(&in_run), bun);
    let listed = catalog::get(&f.db(), None, "ship").unwrap();
    assert_eq!(command(&listed.definition.unwrap()), own);

    // Offered, and not used by itself.
    start.commands.clear();
    let (found, ready): (Preflight, _) = f.executor.check_workflow(&start).await.unwrap();
    assert_eq!(found.check_commands[0].remembered, Some(bun));
    let ready = ready.unwrap().workflow;
    assert_eq!(command(ready.definition()), own);
}

#[tokio::test]
async fn withdrawing_the_approval_does_not_touch_a_run_that_began() {
    let f = Fixture::ready();
    let start = f.typed("plan", with_check());
    let (_, ready) = f.executor.check_workflow(&start).await.unwrap();
    let run = f.executor.save_workflow(&start, ready.unwrap()).await;
    let run = run.unwrap();
    f.step_on(&run).await;
    let before = f.shown(&run).workflow;
    crate::workflow::approval::revoke(&f.db(), WorkflowSource::App, None, "ship").unwrap();
    f.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    f.owner_says(&run, "approve", None).await;
    assert_eq!(f.latest(&run, "Builder").status, A::Running);
    assert_eq!(f.shown(&run).workflow, before);
    // The next start asks.
    let found = f.checked(&start).await;
    assert!(codes(&found).contains(code::COMMANDS_NEED_APPROVAL));
}

/// Later only a bot with a copy can be chosen, so all that could be get one.
#[tokio::test]
async fn a_step_with_a_plugin_gets_a_copy_of_every_bot_it_may_choose() {
    let f = Fixture::ready();
    f.plugin("judge", "return { use = { 'second' }, reason = 'r' }");
    let away = Bot {
        agent: RecipeAgent {
            backend_id: Some("away".into()),
            ..RecipeAgent::default()
        },
        ..text_bot("away", AnswerFormat::Text)
    };
    add_app_bot(&f.db(), away);
    let gone = BackendCheck::Unavailable("signed out".into());
    f.host.backends.lock().unwrap().insert("away".into(), gone);
    let start = f.typed(
        "ask",
        json!({
            "ask": {"type": "agents", "stage": "in_flight", "choose": "lua:judge",
                    "on": {"answered": "done"}},
            "done": {"type": "end", "stage": "done"},
        }),
    );
    let run = f.executor.start_workflow(start).await.unwrap();
    let bots = store::load(&f.db(), &run).unwrap().bots;
    assert!(bots.contains_key("talker") && bots.contains_key("second"));
    assert!(!bots.contains_key("away"));
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.agent(&run).bot, "second");
}

#[tokio::test]
async fn a_start_wakes_the_workspace_and_a_refused_one_does_not() {
    let f = Fixture::ready();
    let start = f.typed("plan", agents_only());
    let asleep = || f.db().list_workspaces().unwrap()[0].sleeping;
    f.db().set_workspace_sleeping("w1", true).unwrap();
    f.write_file("new", "x");
    assert!(f.executor.start_workflow(start.clone()).await.is_err());
    assert!(asleep());
    std::fs::remove_file(f.worktree().join("new")).unwrap();
    f.started(start).await;
    assert!(!asleep());
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn a_workflow_of_the_repository_runs_from_its_own_copy() {
    let f = Fixture::ready();
    f.typed("plan", agents_only());
    let run = f.started(f.repository_start(agents_only())).await;
    let before = f.shown(&run).workflow.unwrap();
    assert_eq!(before.source, WorkflowSource::Repository);
    assert_eq!(before.id, "theirs");
    let listed = active_runs(&f.db()).unwrap();
    assert_eq!(listed[0].source, WorkflowSource::Repository);
    std::fs::remove_dir_all(f.worktree().join(catalog::REPO_WORKFLOWS_DIR)).unwrap();
    f.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    f.owner_says(&run, "approve", None).await;
    assert_eq!(f.latest(&run, "Builder").status, A::Running);
    assert_eq!(f.shown(&run).workflow.unwrap(), before);
}

/// With its commands approved for the repository, only the kind of step is in
/// the way.
#[tokio::test]
async fn an_approval_lets_a_workflow_of_the_repository_run() {
    use crate::workflow::approval::{approve, shown};
    let f = Fixture::ready();
    f.typed("plan", agents_only());
    let start = f.repository_start(with_check());
    let (db, source) = (f.db(), WorkflowSource::Repository);
    let commands = shown(&db, source, Some("r1"), "theirs").unwrap();
    approve(&db, source, Some("r1"), "theirs", &commands.fingerprint).unwrap();
    let found = codes(&f.checked(&start).await);
    assert!(
        found.is_subset(&BTreeSet::from([code::STEP_NOT_SUPPORTED])),
        "{found:?}"
    );
}
