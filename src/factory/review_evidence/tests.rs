//! What an agent may finish under `auto_approve_tasks`, and what the
//! planner does with a task whose review stands.

use std::path::{Path, PathBuf};

use super::*;
use crate::factory::FactoryError;
use crate::factory::journal::{add_owner_action, complete_owner_action};
use crate::factory::owner_review::request_task_changes;
use crate::factory::review_rounds::RoundOpened;
use crate::factory::runs::{RunOutcome, mark_running, plan_run_as, settle_run};
use crate::factory::state::{get_task, move_task, move_task_for_agent};
use crate::factory::state_machine::{
    ConvergenceOutcome, NextAction, plan_next_actions, record_ready_to_integrate,
};
use crate::factory::test_support::*;
use crate::model::TaskStage;
use crate::model::factory_review_loop::{LoopThen, ReviewLoop};

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    db: Database,
    f: Factory,
    t: FactoryTask,
}

fn fx(review_loop: Option<ReviewLoop>) -> Fx {
    let (dir, path, mut f) = file_db_with_factory();
    let db = open(&path);
    f.permissions.auto_approve_tasks = true;
    for role in &mut f.recipe.roles {
        if role.kind == RoleKind::Review {
            role.review_loop = review_loop.clone();
        }
    }
    db.update_factory(&f).unwrap();
    let t = add_task(&db, &f, "t");
    Fx {
        _dir: dir,
        path,
        db,
        f,
        t,
    }
}

async fn settle_rounds(path: &Path, f: &Factory) {
    rounds::resolve::sweep(path, &f.id, chrono::Utc::now())
        .await
        .unwrap();
}

impl Fx {
    fn task(&self) -> FactoryTask {
        get_task(&self.db, &self.t.id).unwrap()
    }

    fn work(&self, kind: RoleKind) -> String {
        let run = plan_ok(&self.db, &self.f, Some(&self.task()), kind);
        let session = format!("s-{}", run.id);
        mark_running(&self.db, &run.id, "w1", &session).unwrap();
        let report = serde_json::json!({
            "status": "completed", "prUrl": null, "branch": "b", "checks": [],
            "decisions": [], "unverified": [], "summary": "done",
        });
        settle(&self.db, &run.id, report);
        run.id
    }

    /// Claim a round at `head` and start its `count` reviewers.
    fn start_reviewers(&self, head: Option<&str>, count: usize) -> Vec<String> {
        let state = rounds::task_loop(&self.db, &self.f.recipe, &self.task(), None).unwrap();
        let ids: Vec<String> = (0..count)
            .map(|_| uuid::Uuid::new_v4().to_string())
            .collect();
        let opened = RoundOpened {
            round: state.next_round(),
            epoch: state.epoch,
            role_id: "review".into(),
            members: ids.clone(),
            labels: vec!["m".into(); count],
            head_sha: head.map(Into::into),
            loop_on: state.is_on(),
            ..Default::default()
        };
        rounds::claim_round(&self.db, &self.f.id, &self.t.id, &opened)
            .unwrap()
            .unwrap();
        for id in &ids {
            let req = plan(&self.f, Some(&self.task()), RoleKind::Review);
            plan_run_as(&self.db, req, id.clone()).unwrap();
            mark_running(&self.db, id, "w1", &format!("s-{id}")).unwrap();
        }
        ids
    }

    /// One review round at `head`; `passes` or raises one P1.
    async fn review(&self, head: Option<&str>, passes: bool) {
        let ids = self.start_reviewers(head, 1);
        settle(&self.db, &ids[0], review_json(passes));
        settle_rounds(&self.path, &self.f).await;
    }

    fn to_awaiting(&self) {
        for stage in [TaskStage::InReview, TaskStage::AwaitingApproval] {
            if self.task().stage != stage {
                move_task(&self.db, &self.t.id, stage, None).unwrap();
            }
        }
    }

    /// The agent's move to `done` with the branch at `head`.
    fn finish(&self, head: Option<&str>) -> std::result::Result<(), ReviewGap> {
        match move_task_for_agent(&self.db, &self.t.id, TaskStage::Done, None, head) {
            Ok(_) => Ok(()),
            Err(e @ FactoryError::ReviewRequired { .. }) => {
                assert_eq!(e.code(), "approval_required");
                assert_eq!(self.task().stage, TaskStage::AwaitingApproval);
                let FactoryError::ReviewRequired { gap, .. } = e else {
                    unreachable!()
                };
                Err(gap)
            }
            Err(e) => panic!("unexpected {e}"),
        }
    }

    fn planned(&self) -> Vec<NextAction> {
        plan_next_actions(&self.db, &self.f.id, false, false)
            .unwrap()
            .actions
    }
}

fn review_json(passes: bool) -> serde_json::Value {
    let (verdict, blocking) = if passes {
        ("approve", serde_json::json!([]))
    } else {
        let finding = serde_json::json!({
            "path": "a.rs", "line": 1, "priority": "P1", "scenario": "x", "fix": "y"
        });
        ("changes_requested", serde_json::json!([finding]))
    };
    serde_json::json!({
        "verdict": verdict, "blocking": blocking, "nits": [],
        "risksChecked": [], "summary": "read it",
    })
}

fn settle(db: &Database, run_id: &str, report: serde_json::Value) {
    let outcome = RunOutcome::Completed {
        report: Some(report),
    };
    settle_run(db, run_id, outcome).unwrap();
}

#[tokio::test]
async fn a_task_walked_to_approval_without_a_review_is_refused() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c1")), Err(ReviewGap::NotReviewed));

    // The owner's approval still finishes it, whatever was reviewed.
    let ask = add_owner_action(&fx.db, &fx.f.id, Some(&fx.t.id), "approve").unwrap();
    complete_owner_action(&fx.db, &fx.f.id, ask.id, "ok").unwrap();
    assert_eq!(fx.finish(None), Ok(()));
}

#[tokio::test]
async fn a_passed_review_finishes_the_task_only_at_the_reviewed_commit() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), true).await;
    fx.to_awaiting();
    assert_eq!(fx.finish(None), Err(ReviewGap::CommitUnknown));
    assert_eq!(
        fx.finish(Some("c2")),
        Err(ReviewGap::CommitMoved {
            reviewed: "c1".into(),
            current: "c2".into()
        })
    );
    assert_eq!(fx.finish(Some("c1")), Ok(()));
}

#[tokio::test]
async fn a_review_whose_commit_was_never_read_does_not_count() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.review(None, true).await;
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c1")), Err(ReviewGap::CommitUnknown));
}

#[tokio::test]
async fn an_older_approval_never_stands_in_for_the_newest_round() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), true).await;
    fx.review(Some("c1"), false).await;
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c1")), Err(ReviewGap::NotPassed));
}

/// The gap of #1348: the fix worker's own word used to approve the task.
#[tokio::test]
async fn a_fix_is_reviewed_again_before_auto_approval() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), false).await;
    let fix = fx.work(RoleKind::Fix);
    assert!(
        matches!(fx.planned().as_slice(), [NextAction::SpawnReview { task_id, .. }] if *task_id == fx.t.id),
        "{:?}",
        fx.planned()
    );
    fx.to_awaiting();
    // Same commit or not, the fix came after the review.
    assert_eq!(
        fx.finish(Some("c1")),
        Err(ReviewGap::WorkSinceReview { run_id: fix })
    );
}

#[tokio::test]
async fn without_auto_approve_a_routine_fix_still_goes_straight_to_the_owner() {
    let mut fx = fx(None);
    fx.f.permissions.auto_approve_tasks = false;
    fx.db.update_factory(&fx.f).unwrap();
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), false).await;
    fx.work(RoleKind::Fix);
    assert!(matches!(
        fx.planned().as_slice(),
        [NextAction::AdvanceApproved {
            outcome: ConvergenceOutcome::AskOwnerApproval,
            ..
        }]
    ));
}

#[tokio::test]
async fn an_owner_change_request_outlives_the_round_it_withdrew() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), true).await;
    fx.to_awaiting();
    request_task_changes(&fx.db, &fx.f.id, &fx.t.id, "rename it").unwrap();
    // Sent back and brought up again with nothing done about it.
    move_task(&fx.db, &fx.t.id, TaskStage::InFlight, None).unwrap();
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c1")), Err(ReviewGap::ChangesRequested));

    // Reviewing the same work again does not answer the request either, and
    // the app does not start such a review itself.
    move_task(&fx.db, &fx.t.id, TaskStage::InFlight, None).unwrap();
    assert!(fx.planned().is_empty(), "{:?}", fx.planned());
    fx.review(Some("c1"), true).await;
    assert!(fx.planned().is_empty(), "{:?}", fx.planned());
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c1")), Err(ReviewGap::ChangesRequested));

    fx.work(RoleKind::Fix);
    fx.review(Some("c2"), true).await;
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c2")), Ok(()));
}

/// Work the owner sent back that no review followed yet: the app waits for
/// the fix they asked for rather than reviewing the old work.
#[tokio::test]
async fn work_older_than_a_change_request_is_not_sent_to_review() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.to_awaiting();
    request_task_changes(&fx.db, &fx.f.id, &fx.t.id, "rename it").unwrap();
    move_task(&fx.db, &fx.t.id, TaskStage::InFlight, None).unwrap();
    assert!(fx.planned().is_empty(), "{:?}", fx.planned());
    fx.work(RoleKind::Fix);
    assert!(matches!(
        fx.planned().as_slice(),
        [NextAction::SpawnReview { .. }]
    ));
}

/// Round 2's reviewer failed: round 1's approval must not advance the task,
/// and the failure must reach the lead rather than be marked handled.
#[tokio::test]
async fn a_failed_second_review_wakes_the_lead_instead_of_advancing() {
    let fx = fx(None);
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), true).await;
    assert_eq!(fx.planned().len(), 1);
    let id = fx.start_reviewers(Some("c2"), 1).remove(0);
    let error = "timed out".to_string();
    settle_run(&fx.db, &id, RunOutcome::Failed { error }).unwrap();
    settle_rounds(&fx.path, &fx.f).await;
    assert!(fx.planned().is_empty(), "{:?}", fx.planned());
    fx.to_awaiting();
    assert_eq!(fx.finish(Some("c2")), Err(ReviewGap::NotPassed));
}

/// Two reviewers, no merge: the last one's approval does not hide the
/// other's findings.
#[tokio::test]
async fn an_unmerged_panel_passes_only_when_every_reviewer_approves() {
    for (first_passes, want) in [(false, Err(ReviewGap::NotPassed)), (true, Ok(()))] {
        let fx = fx(None);
        fx.work(RoleKind::Implement);
        let ids = fx.start_reviewers(Some("c1"), 2);
        settle(&fx.db, &ids[0], review_json(first_passes));
        settle(&fx.db, &ids[1], review_json(true));
        settle_rounds(&fx.path, &fx.f).await;
        assert_eq!(fx.planned().len(), usize::from(first_passes));
        fx.to_awaiting();
        assert_eq!(fx.finish(Some("c1")), want);
    }
}

#[tokio::test]
async fn a_loop_passes_when_it_converged_or_its_findings_were_accepted() {
    let review_loop = |then| ReviewLoop {
        auto_rounds: 1,
        then,
        ..ReviewLoop::default()
    };
    let converged = fx(Some(review_loop(LoopThen::Ask)));
    converged.work(RoleKind::Implement);
    converged.review(Some("c1"), true).await;
    converged.to_awaiting();
    assert_eq!(converged.finish(Some("c1")), Ok(()));

    // `then: continue` is the owner's standing word to go on.
    let goes_on = fx(Some(review_loop(LoopThen::Continue)));
    goes_on.work(RoleKind::Implement);
    goes_on.review(Some("c1"), false).await;
    goes_on.to_awaiting();
    assert_eq!(goes_on.finish(Some("c1")), Ok(()));

    let asks = fx(Some(review_loop(LoopThen::Ask)));
    asks.work(RoleKind::Implement);
    asks.review(Some("c1"), false).await;
    asks.to_awaiting();
    // The loop's own ask is open, so the owner is already being asked.
    let err = move_task_for_agent(&asks.db, &asks.t.id, TaskStage::Done, None, Some("c1"));
    assert_eq!(err.unwrap_err().code(), "approval_required");
}

/// The stage moved, then the app quit before the task was finished or
/// handed to the lead.
#[tokio::test]
async fn an_auto_approval_cut_short_is_planned_again_until_handed_over() {
    let mut fx = fx(None);
    fx.f.permissions.merge_after_approval = true;
    fx.db.update_factory(&fx.f).unwrap();
    fx.work(RoleKind::Implement);
    fx.review(Some("c1"), true).await;
    fx.to_awaiting();
    let planned = fx.planned();
    let [
        NextAction::AdvanceApproved {
            outcome: ConvergenceOutcome::AutoApproveForLeadMerge,
            round_key,
            ..
        },
    ] = planned.as_slice()
    else {
        panic!("{planned:?}");
    };
    // Not while the lead is at work on it.
    let busy = plan_next_actions(&fx.db, &fx.f.id, true, false).unwrap();
    assert!(busy.actions.is_empty(), "{busy:?}");

    record_ready_to_integrate(&fx.db, &fx.f, &fx.task(), round_key, "").unwrap();
    assert!(fx.planned().is_empty());
}
