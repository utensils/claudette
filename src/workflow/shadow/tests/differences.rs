//! Where the two planners are meant to disagree, each with its reason.

use super::*;

#[tokio::test]
async fn a_fix_the_owner_would_approve_unreviewed() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Blocking).await;
    fx.agree(Move::StartFix);
    fx.fix();
    fx.differ(Move::Advance, Move::StartReview, Reason::NotReviewed);
    fx.advance();
    fx.differ(Move::Wait, Move::StartReview, Reason::NotReviewed);
    fx.approve();
    fx.differ(Move::Finish, Move::StartReview, Reason::NotReviewed);
}

#[tokio::test]
async fn a_growth_stop_the_format_cannot_express() {
    let mut fx = Fx::new(looped(3, LoopThen::Ask));
    fx.implement();
    fx.review(Verdict::Blocking).await;
    fx.agree(Move::StartFix);
    // Growth is measured on a real branch, so its result is written here.
    let changed = fx.db.conn().execute(
        r#"UPDATE factory_events SET data_json = json_set(data_json, '$.record.step', json(
             '{"step":"ask_owner","reason":{"kind":"growth","rules":["preexisting_p0"]}}'))
           WHERE json_extract(data_json, '$.event') = 'review_round_resolved'"#,
        [],
    );
    assert_eq!(changed.unwrap(), 1);
    fx.differ(Move::Wait, Move::StartFix, Reason::GrowthStop);
    fx.answer(LoopAnswer::RunRound);
    fx.agree(Move::StartFix);
}

#[tokio::test]
async fn a_change_request_is_the_leads_to_start() {
    for settings in every_setting() {
        let unreviewed = fixes_go_unreviewed(&settings);
        // Approved without a click, the task is done, and past any request.
        if settings.auto_approve && !settings.lead_merges {
            continue;
        }
        let mut fx = Fx::new(settings);
        fx.implement();
        fx.review(Verdict::Clean).await;
        fx.advance();
        fx.request_changes();
        fx.differ(Move::Wait, Move::StartFix, Reason::ChangeRequest);
        // From there on they agree, but for what a fix always differs in.
        fx.to(TaskStage::InFlight);
        fx.fix();
        if unreviewed {
            fx.differ(Move::Advance, Move::StartReview, Reason::NotReviewed);
        } else {
            fx.agree(Move::StartReview);
        }
    }
}

/// The lead's fix is not all that is missing: the engine wants the work it
/// was asked about reviewed.
#[tokio::test]
async fn a_change_request_on_a_fix_nobody_reviewed() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Blocking).await;
    fx.fix();
    fx.advance();
    fx.request_changes();
    fx.differ(Move::Wait, Move::StartReview, Reason::NotReviewed);
}

/// Back in flight, the factory waits only for the fix the owner asked for.
#[tokio::test]
async fn a_change_request_on_work_the_lead_took_past_review() {
    let mut fx = Fx::new(Settings {
        lead_merges: true,
        ..auto()
    });
    fx.implement();
    fx.to_approval();
    fx.request_changes();
    fx.differ(Move::Wait, Move::StartReview, Reason::NotReviewed);
    fx.to(TaskStage::InFlight);
    fx.differ(Move::Wait, Move::StartReview, Reason::ChangeRequest);
}

/// Its newest reviewer approved, and hides the other's findings.
#[tokio::test]
async fn a_panel_that_nobody_merged() {
    let mut fx = Fx::new(plain());
    fx.implement();
    let verdicts = [Verdict::Blocking, Verdict::Clean];
    fx.review_at(Some(fx.head()), &verdicts).await;
    fx.differ(Move::Advance, Move::StartFix, Reason::SplitPanel);
}

#[tokio::test]
async fn a_review_of_a_commit_nobody_could_read() {
    let mut fx = Fx::new(auto());
    fx.implement();
    fx.review_at(None, &[Verdict::Clean]).await;
    fx.differ(Move::Advance, Move::StartReview, Reason::CommitUnknown);
}

#[tokio::test]
async fn a_blocked_run_finished_as_a_fix_uses_up_the_fix_round() {
    let mut fx = Fx::new(auto());
    fx.work(RoleKind::Implement, "blocked");
    fx.fix();
    fx.agree(Move::StartReview);
    fx.review(Verdict::Blocking).await;
    fx.differ(Move::Wait, Move::StartFix, Reason::FixAlreadyUsed);
}

#[tokio::test]
async fn a_review_nobody_asked_for() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Clean).await;
    fx.agree(Move::Advance);
    fx.review(Verdict::Blocking).await;
    fx.differ(Move::StartFix, Move::Advance, Reason::OutsidePipeline);
}

#[tokio::test]
async fn a_task_moved_back_by_hand() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Clean).await;
    fx.to(TaskStage::InFlight);
    fx.differ(Move::Wait, Move::Advance, Reason::OutsidePipeline);
}
