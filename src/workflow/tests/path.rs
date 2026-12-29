use super::*;
use crate::model::TaskStage;
use crate::workflow::format::{Access, Report};
use crate::workflow::state::Position;

#[test]
fn plan_approve_implement_check_review_incorporate_approve() {
    let mut sim = Sim::new(plan_to_pr());
    let stage = |sim: &Sim| sim.state.stage(sim.workflow.definition());

    sim.expect("plan");
    assert_eq!(
        sim.open().kind,
        ActionKind::RunAgent {
            agent: "planner".into(),
            access: Access::Read,
            report: Report::Plan,
            session: None,
        }
    );
    sim.finish("ready", "c0");
    sim.expect("approve_plan");
    sim.answer("revise");
    sim.expect("plan");
    sim.finish("ready", "c0");
    assert_eq!(sim.missing(), [""; 0]);
    sim.answer("approve");
    sim.expect("implement");
    assert_eq!(sim.state.decision, None, "a plan is not a commit");

    sim.finish("completed", "c1");
    sim.expect("checks");
    let run = vec!["make".into(), "check".into()];
    assert_eq!(sim.open().kind, ActionKind::RunCommand { run });
    assert_eq!(sim.open().commit, commit("c1"));
    sim.finish("passed", "c1");

    sim.expect("review");
    let choose = "lua:review-router".into();
    assert_eq!(sim.open().kind, ActionKind::ChooseAgents { choose });
    assert_eq!(stage(&sim), Some(TaskStage::InReview));
    sim.review(&["reviewer", "security-reviewer"], "blocking", "c1");

    sim.expect("incorporate");
    assert_eq!(
        sim.open().kind,
        ActionKind::RunAgent {
            agent: "implementer".into(),
            access: Access::Write,
            report: Report::Worker,
            session: Some("implement".into()),
        }
    );
    sim.finish("completed", "c2");
    sim.finish("passed", "c2");
    sim.review(&["reviewer"], "clean", "c2");

    sim.expect("approve");
    assert_eq!(stage(&sim), Some(TaskStage::AwaitingApproval));
    assert_eq!(sim.missing(), [""; 0]);
    assert_eq!(sim.open().commit, commit("c2"));
    sim.answer("approve");
    assert_eq!(sim.state.current_approval().unwrap().commit, commit("c2"));

    sim.expect("open_pr");
    sim.finish("created", "c2");
    assert_eq!(
        sim.state.position,
        Position::Ended {
            step: "done".into()
        }
    );
    assert_eq!(sim.last, []);
    assert_eq!(stage(&sim), Some(TaskStage::Done));
    sim.assert_ids_unique();
}

#[test]
fn a_bot_answering_is_a_run_with_one_step() {
    let mut sim = Sim::new(one_step(
        json!({ "use": ["helper"], "on": { "answered": "done" } }),
    ));
    sim.finish("answered", "c0");
    sim.expect("done");
    assert!(sim.state.is_over());
}
