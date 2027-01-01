//! A workflow that waits for the owner sleeps with its workspace.

use super::super::super::detail::active::{Ending, active_runs, runs_ended_by};
use super::*;

impl Fixture {
    /// As the app puts a workspace to sleep.
    async fn to_sleep(&self) {
        self.db().set_workspace_sleeping("w1", true).unwrap();
        self.executor.sleep_workspace_runs("w1").await;
    }

    fn asleep(&self) -> bool {
        self.db().list_workspaces().unwrap()[0].sleeping
    }

    /// A workflow at the gate after its plan.
    async fn at_the_gate(&self) -> String {
        let run = self.start(&workflow("plan", steps()), &cast()).await;
        self.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
            .await;
        assert_eq!(self.status(&run), R::NeedsOwner);
        run
    }

    fn ended_by(&self, ending: Ending) -> Vec<String> {
        let runs = runs_ended_by(&self.db(), &ending).unwrap();
        runs.into_iter().map(|r| r.id).collect()
    }
}

fn sleep() -> Ending {
    Ending::Sleep {
        workspace_id: "w1".into(),
    }
}

#[tokio::test]
async fn a_waiting_run_survives_sleep_and_restart_and_goes_on_after_the_answer() {
    let mut f = Fixture::with_git();
    let run = f.at_the_gate().await;
    f.to_sleep().await;
    for _ in 0..2 {
        f.executor.tick(Utc::now()).await.unwrap();
        f.executor.drive(None).await;
        assert_eq!(f.status(&run), R::NeedsOwner);
        f.restart();
        f.open_app().await;
    }
    assert!(f.asleep(), "only the owner wakes it");
    let question = f.question(&run).action_id;
    let answered = f
        .executor
        .answer_and_wake(&run, &question, "approve", Some("go"));
    assert!(matches!(answered.await, Ok(Applied::Changed(_))));
    assert!(!f.asleep());
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.latest(&run, "builder").status, A::Running);
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn sleep_stops_a_workflow_that_is_at_work() {
    let f = Fixture::with_git();
    let run = f.start(&workflow("plan", steps()), &cast()).await;
    assert_eq!(f.ended_by(sleep()), [run.as_str()]);
    f.to_sleep().await;
    assert_eq!(f.status(&run), R::Stopped);
}

/// One that asks should have nothing at work. If it has, it is not kept.
#[tokio::test]
async fn sleep_stops_a_run_that_asks_while_something_is_at_work() {
    for still in [
        "UPDATE workflow_run_agents SET finished_at = NULL",
        "UPDATE workflow_actions SET status = 'claimed' WHERE kind <> 'ask_owner'",
    ] {
        let f = Fixture::with_git();
        let run = f.at_the_gate().await;
        f.db().execute_batch(still).unwrap();
        assert_eq!(f.ended_by(sleep()), [run.as_str()], "{still}");
    }
}

/// Put to sleep by something that did not stop it.
#[tokio::test]
async fn a_look_stops_a_workflow_at_work_in_a_sleeping_workspace() {
    let f = Fixture::with_git();
    let run = f.start(&workflow("plan", steps()), &cast()).await;
    f.db().set_workspace_sleeping("w1", true).unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
}

/// As before: nobody is asked about them later.
#[tokio::test]
async fn sleep_stops_bots_of_a_chat_that_wait() {
    let f = Fixture::with_git();
    let run = f.saved(&["talker", "second"]).await;
    f.host.fail.lock().unwrap().insert(Op::Send);
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.status(&run), R::NeedsOwner);
    f.to_sleep().await;
    assert_eq!(f.status(&run), R::Stopped);
}

#[tokio::test]
async fn archiving_or_closing_the_chat_stops_a_waiting_run() {
    for archive in [true, false] {
        let f = Fixture::with_git();
        let run = f.at_the_gate().await;
        // Only these two end it, and the owner can be asked first.
        assert!(f.ended_by(sleep()).is_empty());
        let (workspace_id, chat_session_id) = ("w1".to_string(), f.chat.clone());
        let ids = [
            f.ended_by(Ending::Archive { workspace_id }),
            f.ended_by(Ending::CloseChat { chat_session_id }),
        ];
        assert_eq!(ids, [[run.as_str()], [run.as_str()]]);
        match archive {
            true => f.executor.stop_workspace_runs("w1").await,
            false => {
                let chat = f.chat.clone();
                f.executor.runtime.add_origin(&chat);
                f.executor.on_session_closed(&chat).await;
            }
        }
        assert_eq!(f.status(&run), R::Stopped);
        assert_eq!(active_runs(&f.db()).unwrap(), []);
    }
}

/// A paired server archives without the executor, and it may have slept.
#[tokio::test]
async fn a_look_stops_a_waiting_run_of_an_archived_workspace() {
    for sleeping in [false, true] {
        let f = Fixture::with_git();
        let run = f.at_the_gate().await;
        f.db().set_workspace_sleeping("w1", sleeping).unwrap();
        let archive = "UPDATE workspaces SET status = 'archived'";
        f.db().execute_batch(archive).unwrap();
        f.executor.tick(Utc::now()).await.unwrap();
        assert_eq!(f.status(&run), R::Stopped, "sleeping: {sleeping}");
    }
}

#[tokio::test]
async fn an_answer_that_does_not_count_wakes_nothing() {
    let f = Fixture::with_git();
    let run = f.at_the_gate().await;
    f.to_sleep().await;
    let question = f.question(&run).action_id;
    let long = "x".repeat(MAX + 1);
    for (action, answer, comment) in [
        ("9/other/ask", "approve", None),
        (question.as_str(), "maybe", None),
        (question.as_str(), "approve", Some(long.as_str())),
    ] {
        let _ = f
            .executor
            .answer_and_wake(&run, action, answer, comment)
            .await;
        assert!(f.asleep(), "{action} {answer}");
        assert_eq!(f.status(&run), R::NeedsOwner);
    }
}

const MAX: usize = super::super::super::MAX_COMMENT_CHARS;

#[tokio::test]
async fn running_now_lists_workflows_with_where_they_are() {
    let f = Fixture::with_git();
    f.saved(&["talker"]).await;
    let run = f.at_the_gate().await;
    f.to_sleep().await;
    let listed = active_runs(&f.db()).unwrap();
    assert_eq!(listed.len(), 1, "bots of a chat are not listed");
    let now = &listed[0];
    assert_eq!(now.id, run);
    assert_eq!((now.workspace_name.as_str(), now.sleeping), ("ws", true));
    assert_eq!(now.title.as_deref(), Some("Ship it"));
    assert_eq!(now.current_step.as_deref(), Some("approve_plan"));
    assert_eq!(now.status, R::NeedsOwner);
}
