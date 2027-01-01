//! The built-in workflow from its start to the pull request.

use super::*;
use crate::plugin_runtime::seed::seed_bundled_plugins;
use crate::workflow::executor::preflight::StartWorkflow;

impl Fixture {
    /// The turn of `bot` that began runs, and ends with `report`.
    async fn works(&self, run: &str, bot: &str, report: &Value) {
        self.is_sent(run, bot).await;
        self.reports(run, bot, report).await;
        self.executor.drive(Some(run)).await;
    }

    async fn is_at(&self, run: &str, step: &str) {
        until(step, || self.step_now(run).as_deref() == Some(step)).await;
    }

    fn step_now(&self, run: &str) -> Option<String> {
        let history = self.shown(run).history;
        history.last().map(|v| v.step.clone())
    }
}

/// A plan, its approval, the work, a command that fails once, the fix, a review
/// by whom a plugin chose, the approval, and one pull request, although the app
/// crashed twice: while the owner was asked, and after the pull request was
/// opened but before anybody knew.
#[tokio::test]
async fn plan_to_pr_runs_from_start_to_end() {
    let mut f = Fixture::with_git();
    f.script(
        "check.sh",
        "echo x >> \"$T/checks\"\ngrep -q good app.txt || { echo 'not good'; exit 1; }\n",
    );
    f.git(&["add", "."]);
    f.git(&["commit", "-m", "a check"]);
    let fake = f.add_provider();
    assert!(seed_bundled_plugins(&f.plugin_dir()).is_empty());
    f.load_plugins();
    *fake.create.lock().unwrap() = Create::HangsAfter;

    let start = StartWorkflow {
        commands: [("checks".to_string(), vec!["./check.sh".to_string()])].into(),
        ..f.to_start_builtin("plan-to-pr")
    };
    let run = f.started(start).await;
    f.works(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    f.is_at(&run, "approve_plan").await;
    f.restart();
    f.open_app().await;
    f.owner_says(&run, "approve", None).await;

    f.is_sent(&run, "implementer").await;
    f.write_file("app.txt", "bad\n");
    f.works(&run, "implementer", &worked("completed")).await;
    until("the fix", || f.agents(&run).len() == 3).await;
    f.is_sent(&run, "implementer").await;
    assert!(f.last_send().1.contains("not good"));
    f.write_file("app.txt", "good\n");
    f.works(&run, "implementer", &worked("completed")).await;
    f.is_at(&run, "review").await;
    until("the review", || f.agents(&run).len() == 4).await;
    f.works(&run, "reviewer", &reviewed(None)).await;
    f.is_at(&run, "approve").await;
    assert_eq!((f.note("checks").as_str(), f.pushed()), ("x\nx\n", None));

    let approved = f.head_sha();
    f.owner_says(&run, "approve", None).await;
    f.executor.drive(Some(&run)).await;
    soon(fake.hangs.notified()).await;
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;

    assert_eq!(f.status(&run), R::Done);
    assert_eq!((fake.creates(), fake.open()), (1, 1));
    assert_eq!(f.pushed().as_ref(), Some(&approved));
    let shown = f.shown(&run);
    let opened = shown.pull_request.unwrap();
    assert_eq!((opened.number, &opened.commit), (1, &approved));
    let steps: Vec<_> = shown.history.iter().map(|v| v.step.as_str()).collect();
    assert_eq!(
        steps,
        [
            "plan",
            "approve_plan",
            "implement",
            "checks",
            "incorporate",
            "checks",
            "review",
            "approve",
            "open_pr",
            "done",
        ]
    );
    f.is_free().await;
}
