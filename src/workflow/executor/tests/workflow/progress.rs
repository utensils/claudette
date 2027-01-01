//! What a screen is told of a run: where it is, and the way it took.

use super::super::super::detail::progress::{StepStatus as S, StepVisit, VisitKind};
use super::super::super::detail::run_detail;
use super::*;

impl Fixture {
    fn way(&self, run: &str) -> Vec<(String, u32, S, Option<String>)> {
        let of = |v: StepVisit| (v.step, v.round, v.status, v.outcome);
        self.shown(run).history.into_iter().map(of).collect()
    }

    fn step_status(&self, run: &str, step: &str) -> S {
        let steps = self.shown(run).steps;
        steps.iter().find(|s| s.step == step).unwrap().status
    }
}

fn visit(
    step: &str,
    round: u32,
    status: S,
    outcome: Option<&str>,
) -> (String, u32, S, Option<String>) {
    (step.into(), round, status, outcome.map(str::to_string))
}

#[tokio::test]
async fn a_run_shows_every_step_round_and_answer() {
    let f = Fixture::with_git();
    let run = f.building().await;
    let now = f.shown(&run);
    assert_eq!(now.current_step.as_deref(), Some("build"));
    assert_eq!(f.step_status(&run, "plan"), S::Done);
    assert_eq!(f.step_status(&run, "build"), S::Running);
    assert_eq!(f.step_status(&run, "review"), S::NotReached);
    assert_eq!(now.asks_before_push, None, "it has no such step");

    f.write_file("app.txt", "two\n");
    f.reports(&run, "builder", &worked("completed")).await;
    let built = f.head_sha();
    f.command_ends(&run, "failed", &ended(2, "1 test failed"))
        .await;
    f.write_file("app.txt", "three\n");
    f.reports(&run, "builder", &worked("completed")).await;
    f.command_ends(&run, "passed", &ended(0, "ok")).await;
    f.reports(&run, "critic", &reviewed(None)).await;
    f.reports(&run, "guard", &reviewed(None)).await;

    assert_eq!(
        f.way(&run),
        [
            visit("plan", 1, S::Done, Some("ready")),
            visit("approve_plan", 1, S::Done, Some("approve")),
            visit("build", 1, S::Done, Some("completed")),
            visit("checks", 1, S::Problem, Some("failed")),
            visit("fix", 1, S::Done, Some("completed")),
            visit("checks", 2, S::Done, Some("passed")),
            visit("review", 1, S::Done, Some("clean")),
            visit("done", 1, S::Done, None),
        ]
    );
    let done = f.shown(&run);
    assert_eq!(done.current_step, None);
    let gate = done.history[1].shown.as_ref().unwrap();
    assert_eq!(gate.plan.as_deref(), Some("1. Add a switch."));
    assert_eq!(done.history[2].commit.as_deref(), Some(built.as_str()));
    let failed = done.history[3].command.as_ref().unwrap();
    assert_eq!(failed.result.output.text, "1 test failed");
    let checks = done.steps.iter().find(|s| s.step == "checks").unwrap();
    assert_eq!((checks.round, checks.status), (2, S::Done));
    assert!(done.history.iter().all(|v| v.finished_at.is_some()));
    // The agents of a visit are found by its number.
    let of_review = done
        .agents
        .iter()
        .filter(|a| a.visit == done.history[6].visit);
    assert_eq!(of_review.count(), 2);
}

/// A gate about a commit lists the results about that commit.
#[tokio::test]
async fn a_gate_shows_the_results_about_its_commit() {
    let f = Fixture::with_git();
    let mut steps = steps();
    // First by its id, last to run.
    let mut review = steps.as_object_mut().unwrap().remove("review").unwrap();
    review["on"]["clean"] = json!("approve");
    steps["a_review"] = review;
    steps["checks"]["on"]["passed"] = json!("a_review");
    steps["approve"] = json!({"type": "gate", "stage": "awaiting_approval",
                              "on": {"approve": "open", "request_changes": "fix"}});
    steps["open"] = json!({"type": "scm", "stage": "awaiting_approval",
                           "action": "create_pull_request", "on": {"created": "done"}});
    let run = f.start(&workflow("plan", steps), &cast()).await;
    f.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    f.owner_says(&run, "approve", None).await;
    f.write_file("app.txt", "two\n");
    f.reports(&run, "builder", &worked("completed")).await;
    f.command_ends(&run, "passed", &ended(0, "ok")).await;
    f.reports(&run, "critic", &reviewed(None)).await;
    f.reports(&run, "guard", &reviewed(None)).await;

    assert_eq!(f.step_status(&run, "approve"), S::NeedsOwner);
    assert_eq!(f.shown(&run).asks_before_push, Some(true));
    let shown = f.shown(&run).history.pop().unwrap().shown.unwrap();
    // It asks about the work, no longer about the plan.
    assert_eq!(shown.plan, None);
    let results: Vec<_> = (shown.results.iter())
        .map(|r| (r.step.as_str(), r.outcome.as_str()))
        .collect();
    let ran = [
        ("build", "completed"),
        ("checks", "passed"),
        ("a_review", "clean"),
    ];
    assert_eq!(results, ran);
    let head = f.head_sha();
    assert!(
        shown
            .results
            .iter()
            .all(|r| r.commit.as_deref() == Some(head.as_str()))
    );
}

#[tokio::test]
async fn a_step_that_gave_nothing_is_a_problem_the_owner_is_asked_about() {
    let f = Fixture::with_git();
    let run = f.building().await;
    f.write_file("app.txt", "two\n");
    f.reports(&run, "builder", &worked("completed")).await;
    f.db()
        .set_workspace_code_trust("w1", crate::model::CodeTrust::Untrusted)
        .unwrap();
    f.executor.drive(Some(&run)).await;
    let shown = f.shown(&run);
    assert_eq!(f.step_status(&run, "checks"), S::NeedsOwner);
    let [.., checks, asked] = shown.history.as_slice() else {
        panic!("{:?}", shown.history);
    };
    assert_eq!(
        (checks.status, checks.outcome.as_deref()),
        (S::Problem, None)
    );
    assert_eq!(asked.kind, VisitKind::AskOwner);
    assert_eq!(asked.step, "checks");
    assert!(asked.problem.is_some() && checks.problem.is_some());

    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(f.step_status(&run, "checks"), S::Problem);
    assert_eq!(f.way(&run).last().unwrap().2, S::Stopped);
}

/// Two reviewers with one problem have one finding, also once the fix began
/// and `combined` is about that.
#[tokio::test]
async fn each_visit_keeps_what_its_reviewers_found() {
    let f = Fixture::with_git();
    let run = f.building().await;
    f.write_file("app.txt", "two\n");
    f.reports(&run, "builder", &worked("completed")).await;
    f.command_ends(&run, "passed", &ended(0, "ok")).await;
    let found = reviewed(Some(("app.txt", 1, "it breaks")));
    f.reports(&run, "critic", &found).await;
    let at_review = f.shown(&run).history.pop().unwrap();
    assert_eq!(at_review.combined, None, "one is still at work");
    f.reports(&run, "guard", &found).await;
    let shown = f.shown(&run);
    assert_eq!(shown.current_step.as_deref(), Some("fix"));
    assert_eq!(shown.combined, None);
    let with_one: Vec<_> = (shown.history.iter())
        .filter_map(|v| Some((v.step.as_str(), v.combined.as_ref()?)))
        .collect();
    let [("review", combined)] = with_one.as_slice() else {
        panic!("{with_one:?}");
    };
    assert_eq!(combined.findings.len(), 1);
    assert_eq!(combined.findings[0].raised_by, ["critic", "guard"]);
}

/// Reading it ends it, and that is what the reader is told.
#[tokio::test]
async fn a_run_that_cannot_be_read_is_shown_as_it_ended() {
    let f = Fixture::with_git();
    let run = f.start(&workflow("plan", steps()), &cast()).await;
    f.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
        .await;
    let waiting = f.db().get_workflow_run(&run).unwrap().unwrap();
    assert_eq!(waiting.status, R::NeedsOwner);
    f.db()
        .execute_batch("UPDATE workflow_runs SET state_json = '{}'")
        .unwrap();
    let shown = run_detail(&f.db(), waiting).unwrap();
    assert_eq!(shown.run.status, R::Failed);
    assert!(shown.run.ended_at.is_some() && shown.question.is_none());
    assert!(shown.workflow.is_none());
}

#[tokio::test]
async fn a_stopped_run_shows_where_it_was() {
    let f = Fixture::with_git();
    let run = f.building().await;
    f.executor.stop_run(&run).await.unwrap();
    let shown = f.shown(&run);
    assert_eq!(shown.current_step, None);
    assert_eq!(f.step_status(&run, "build"), S::Stopped);
    assert_eq!(f.step_status(&run, "review"), S::NotReached);
}

/// The chat card of bots reads the fields it always did.
#[tokio::test]
async fn bots_of_a_chat_have_no_workflow() {
    let f = Fixture::new();
    let (run, _) = f.running(&["talker"]).await;
    let shown = f.shown(&run);
    assert!(shown.workflow.is_none() && shown.current_step.is_none());
    assert!(shown.steps.is_empty() && shown.history.is_empty());
    let json = serde_json::to_value(&shown).unwrap();
    for field in [
        "id", "status", "agents", "question", "combined", "choice", "answers",
    ] {
        assert!(json.get(field).is_some(), "{field}");
    }
    assert_eq!(json["id"], run);
}
