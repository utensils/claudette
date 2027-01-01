//! Commands and source control: carried out in one place, and never twice
//! without the owner.

use super::*;

fn only(step: Value) -> Workflow {
    let mut step = step;
    step["stage"] = json!("in_flight");
    step["needs_approval"] = json!(false);
    let done = json!({"type": "end", "stage": "done"});
    workflow("act", json!({"act": step, "done": done}))
}

fn kinds() -> [Workflow; 2] {
    [
        only(json!({"type": "command", "run": ["make"],
                    "on": {"passed": "done", "failed": "done"}})),
        only(json!({"type": "scm", "action": "create_pull_request", "on": {"created": "done"}})),
    ]
}

fn failed(reason: &str) -> Why {
    Why::ActionFailed {
        reason: reason.into(),
    }
}

#[tokio::test]
async fn what_this_version_cannot_do_asks_the_owner() {
    for workflow in kinds() {
        let f = Fixture::with_git();
        let run = f.start(&workflow, &Bots::new()).await;
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.why(&run), failed("not_supported"));
        assert_eq!(*f.env.asked.lock().unwrap(), [run]);
    }
}

/// Somebody began it and did not say how it ended. It may have done anything.
#[tokio::test]
async fn an_action_a_crash_interrupted_is_not_begun_again() {
    for workflow in kinds() {
        let mut f = Fixture::with_git();
        let run = f.start(&workflow, &Bots::new()).await;
        let action = store::pending_actions(&f.db(), &run).unwrap().remove(0);
        let me = f.executor.runtime.owner().clone();
        store::claim_action(&f.db(), &run, &action.id, &me).unwrap();
        f.restart();
        f.open_app().await;
        assert_eq!(f.why(&run), failed("interrupted"));
    }
}
