//! The way a run took, told from events alone.

use serde_json::{Value, json};

use super::*;
use crate::workflow::Workflow;

/// Build, review, and fix what the review found. `failed` is what happens when
/// an agent gives nothing.
fn run(failed: Value, exhausted: &str) -> LoadedRun {
    let definition = json!({
        "version": 1, "id": "ship", "start": "build",
        "defaults": {"failed": failed},
        "steps": {
            "build": {"type": "agents", "stage": "in_flight", "use": ["builder"],
                      "access": "write", "on": {"completed": "review"}},
            "review": {"type": "agents", "stage": "in_review", "use": ["critic"],
                       "report": "findings", "max_rounds": 2,
                       "on": {"clean": "approve", "blocking": "fix"}},
            "fix": {"type": "agents", "stage": "in_flight", "use": ["builder"],
                    "access": "write", "max_rounds": 1, "exhausted": exhausted,
                    "on": {"completed": "review"}},
            "rework": {"type": "agents", "stage": "in_flight", "use": ["builder"],
                       "access": "write", "on": {"completed": "deploy"}},
            "approve": {"type": "gate", "stage": "awaiting_approval", "requires": ["review"],
                        "on": {"approve": "deploy", "request_changes": "rework"}},
            "deploy": {"type": "command", "stage": "awaiting_approval", "run": ["make"],
                       "on": {"passed": "done", "failed": "done"}},
            "done": {"type": "end", "stage": "done"},
        },
    });
    LoadedRun {
        workflow: Workflow::from_value(definition).unwrap(),
        bots: Default::default(),
        state: RunState::new(Some("c1".into())),
        origin: None,
    }
}

/// What the engine makes of `events`, and how it is told.
struct Way {
    run: LoadedRun,
    events: Vec<(Event, String)>,
}

impl Way {
    fn of(run: LoadedRun) -> Self {
        let mut way = Self {
            run,
            events: Vec::new(),
        };
        way.then(Event::Start);
        way
    }

    fn then(&mut self, event: Event) -> &mut Self {
        let next = apply(&self.run.workflow, &self.run.state, &event);
        assert_eq!(next.ignored, None, "{event:?}");
        self.run.state = next.state;
        let at = format!("t{}", self.events.len());
        self.events.push((event, at));
        self
    }

    fn open(&self) -> String {
        match &self.run.state.position {
            Position::Working { work, .. } => work[0].action.clone(),
            Position::Gate { action, .. } | Position::AskOwner { action, .. } => action.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn gives(&mut self, outcome: &str, commit: &str) -> &mut Self {
        let (action, outcome) = (self.open(), outcome.into());
        let commit = Some(commit.into());
        self.then(Event::Finished {
            action,
            outcome,
            commit,
        })
    }

    fn fails(&mut self) -> &mut Self {
        let action = self.open();
        let reason = "time_limit".into();
        self.then(Event::Failed { action, reason })
    }

    fn says(&mut self, answer: &str) -> &mut Self {
        let action = self.open();
        let answer = answer.into();
        self.then(Event::Answered { action, answer })
    }

    fn moves(&mut self, commit: Option<&str>) -> &mut Self {
        let commit = commit.map(str::to_string);
        self.then(Event::CommitChanged { commit })
    }

    fn history(&self) -> Vec<StepVisit> {
        replay(&self.run, &[], Some("c1".into()), &self.events).unwrap()
    }

    /// The step, its result, where the run went and whether that counted.
    fn last_closed(&self) -> (String, String, String, bool) {
        let history = self.history();
        let visit = history.into_iter().rfind(|v| v.finished_at.is_some());
        let visit = visit.unwrap();
        let next = visit.next.unwrap_or_default();
        (
            visit.step,
            visit.outcome.unwrap_or_default(),
            next,
            visit.counted,
        )
    }
}

fn closed(step: &str, outcome: &str, next: &str, counted: bool) -> (String, String, String, bool) {
    (step.into(), outcome.into(), next.into(), counted)
}

/// Also when the same failure comes twice, and when the next step has no
/// rounds left, which takes the place of the problem in the state.
#[test]
fn a_step_that_gave_nothing_is_a_problem_every_time() {
    let mut way = Way::of(run(json!({"retry": 0, "then": "fix"}), "ask_owner"));
    way.gives("completed", "c2").fails();
    way.gives("completed", "c3").fails();
    let history = way.history();
    let reviews: Vec<_> = history.iter().filter(|v| v.step == "review").collect();
    assert_eq!(reviews.len(), 2);
    for review in reviews {
        assert_eq!(review.status, StepStatus::Problem);
        let problem = review.problem.as_ref().unwrap();
        let agents = BTreeMap::from([("critic".to_string(), "time_limit".to_string())]);
        assert_eq!(problem.step, "review");
        assert_eq!(problem.why, Why::AgentsFailed { agents });
    }
    // The second found `fix` out of rounds, and the owner is asked about that.
    let asked = history.last().unwrap();
    assert_eq!(
        (asked.step.as_str(), asked.status),
        ("fix", StepStatus::NeedsOwner)
    );
    assert_eq!(way.last_closed(), closed("review", "", "ask_owner", true));
}

#[test]
fn changes_that_could_not_be_committed_are_a_problem() {
    let mut way = Way::of(run(json!({"retry": 1, "then": "ask_owner"}), "ask_owner"));
    let (action, reason) = (way.open(), "hook".to_string());
    way.then(Event::CommitFailed {
        action,
        reason: reason.clone(),
    });
    let build = &way.history()[0];
    assert_eq!(build.status, StepStatus::Problem);
    assert_eq!(
        build.problem.as_ref().unwrap().why,
        Why::CommitFailed { reason }
    );
}

#[test]
fn a_step_is_replaced_only_when_the_commit_moved_under_it() {
    for by_result in [true, false] {
        let mut way = Way::of(run(json!({"retry": 0, "then": "ask_owner"}), "ask_owner"));
        way.gives("completed", "c2");
        match by_result {
            true => way.gives("clean", "c3"),
            false => way.moves(Some("c3")),
        };
        let history = way.history();
        let review = &history[1];
        assert_eq!(
            (review.step.as_str(), review.status),
            ("review", StepStatus::Replaced)
        );
        assert_eq!((&review.problem, &review.outcome), (&None, &None));
        assert_eq!(way.last_closed(), closed("review", "", "review", true));
        // It began again without spending a round.
        let steps = steps(way.run.workflow.definition(), &way.run.state, &history);
        let review = steps.iter().find(|s| s.step == "review").unwrap();
        assert_eq!(review.round, 2);
        assert_eq!(review.rounds, Some(Rounds { used: 1, limit: 2 }));
        let build = steps.iter().find(|s| s.step == "build").unwrap();
        assert_eq!(build.rounds, None);
    }
}

#[test]
fn an_approval_that_did_not_count_says_so() {
    let policy = || json!({"retry": 0, "then": "ask_owner"});
    let mut way = Way::of(run(policy(), "ask_owner"));
    way.gives("completed", "c2").gives("clean", "c2");
    assert_eq!(
        way.last_closed(),
        closed("review", "clean", "approve", true)
    );
    // The commit moves twice, until the review has no round left.
    way.moves(Some("c3")).gives("clean", "c3").moves(Some("c4"));
    let missing = way.history().pop().unwrap().shown.unwrap().missing;
    assert_eq!(missing, ["review"]);
    way.says("approve");
    assert_eq!(
        way.last_closed(),
        closed("approve", "approve", "review", false)
    );
    way.gives("clean", "c4").says("approve");
    assert_eq!(
        way.last_closed(),
        closed("approve", "approve", "deploy", true)
    );

    // Nobody knows the commit. The gate asks again.
    let definition = json!({
        "version": 1, "id": "ship", "start": "approve",
        "steps": {
            "approve": {"type": "gate", "stage": "awaiting_approval",
                        "on": {"approve": "done", "stop": "done"}},
            "done": {"type": "end", "stage": "done"},
        },
    });
    let mut way = Way::of(LoadedRun {
        workflow: Workflow::from_value(definition).unwrap(),
        ..run(policy(), "ask_owner")
    });
    way.moves(None).says("approve");
    assert_eq!(
        way.last_closed(),
        closed("approve", "approve", "approve", false)
    );
    way.says("stop");
    let history = way.history();
    let gate = history.iter().rfind(|v| v.step == "approve").unwrap();
    assert!(gate.counted && gate.next.as_deref() == Some("done"));
}

#[test]
fn a_step_that_needs_an_approval_leads_to_its_gate() {
    let mut way = Way::of(run(json!({"retry": 0, "then": "ask_owner"}), "ask_owner"));
    way.gives("completed", "c2").gives("clean", "c2");
    way.says("request_changes");
    // The definition says `deploy`. The gate first wants a review.
    way.gives("completed", "c3");
    assert_eq!(
        way.last_closed(),
        closed("rework", "completed", "review", true)
    );
}

#[test]
fn a_step_out_of_rounds_leads_to_what_is_named_for_that() {
    let mut way = Way::of(run(json!({"retry": 0, "then": "ask_owner"}), "done"));
    way.gives("completed", "c2").gives("blocking", "c2");
    way.gives("completed", "c3").gives("blocking", "c3");
    assert_eq!(way.last_closed().0, "done");
    let history = way.history();
    let review = history.iter().rfind(|v| v.step == "review").unwrap();
    assert_eq!(review.next.as_deref(), Some("done"));
    assert_eq!(review.outcome.as_deref(), Some("blocking"));
}

#[test]
fn events_that_do_not_lead_to_the_state_tell_nothing() {
    let mut way = Way::of(run(json!({"retry": 0, "then": "ask_owner"}), "ask_owner"));
    way.gives("completed", "c2");
    way.events.pop();
    assert_eq!(replay(&way.run, &[], Some("c1".into()), &way.events), None);
}
