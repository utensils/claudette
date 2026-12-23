//! Runs factory tasks as the app would, and compares both planners at every
//! step.

use std::path::PathBuf;

use super::*;
use crate::factory::journal::{add_owner_action, complete_owner_action};
use crate::factory::owner_review::request_task_changes;
use crate::factory::review_rounds::{LoopAnswer, RoundOpened, answer, claim_round, resolve};
use crate::factory::runs::{RunOutcome, mark_running, plan_run_as, settle_run};
use crate::factory::state::{get_task, move_task, pause_factory, set_blocked};
use crate::factory::state_machine::record_ready_to_integrate;
use crate::factory::task_restart::{RestartBy, restart_task};
use crate::factory::test_support::*;
use crate::model::factory_review_loop::{LoopScope, ReviewLoop};

mod differences;
mod guards;

/// Text agents and people wrote, which no log line may hold.
const PRIVATE: &str = "PRIVATE-TEXT";

#[derive(Debug, Clone)]
struct Settings {
    review_loop: Option<ReviewLoop>,
    auto_approve: bool,
    risk: TaskRisk,
    lead_merges: bool,
}

/// No loop, the owner approves, a routine task, no merge.
fn plain() -> Settings {
    Settings {
        review_loop: None,
        auto_approve: false,
        risk: TaskRisk::Routine,
        lead_merges: false,
    }
}

fn auto() -> Settings {
    Settings {
        auto_approve: true,
        ..plain()
    }
}

fn looped(auto_rounds: u32, then: LoopThen) -> Settings {
    Settings {
        review_loop: Some(ReviewLoop {
            auto_rounds,
            then,
            ..ReviewLoop::default()
        }),
        ..plain()
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    db: Database,
    f: Factory,
    t: FactoryTask,
    workspace: &'static str,
    head: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Clean,
    Blocking,
    /// Changes requested, but no finding named.
    Vague,
    Failed,
}

impl Fx {
    fn new(settings: Settings) -> Self {
        // One migrated database, copied: there are hundreds of these.
        static TEMPLATE: LazyLock<(Vec<u8>, Factory)> = LazyLock::new(|| {
            let (_dir, path, f) = file_db_with_factory();
            let db = open(&path);
            let fold = "PRAGMA wal_checkpoint(TRUNCATE)";
            db.conn().query_row(fold, [], |_| Ok(())).unwrap();
            (std::fs::read(&path).unwrap(), f)
        });
        let (template, mut f) = (&TEMPLATE.0, TEMPLATE.1.clone());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        std::fs::write(&path, template).unwrap();
        let db = open(&path);
        f.permissions.auto_approve_tasks = settings.auto_approve;
        f.permissions.merge_after_approval = settings.lead_merges;
        for role in &mut f.recipe.roles {
            if role.kind == RoleKind::Review {
                role.review_loop = settings.review_loop.clone();
            }
        }
        db.update_factory(&f).unwrap();
        let mut t = add_task(&db, &f, PRIVATE);
        t.risk = settings.risk;
        let t = db.update_factory_task(&t).unwrap().unwrap();
        Self {
            _dir: dir,
            path,
            db,
            f,
            t,
            workspace: "w1",
            head: 0,
        }
    }

    fn task(&self) -> FactoryTask {
        get_task(&self.db, &self.t.id).unwrap()
    }

    fn head(&self) -> String {
        format!("c{}", self.head)
    }

    fn work(&mut self, kind: RoleKind, status: &str) -> String {
        self.head += 1;
        let run = plan_ok(&self.db, &self.f, Some(&self.task()), kind);
        mark_running(&self.db, &run.id, self.workspace, &format!("s-{}", run.id)).unwrap();
        let report = serde_json::json!({
            "status": status, "prUrl": null, "branch": "b", "checks": [],
            "decisions": [], "unverified": [], "summary": PRIVATE,
        });
        self.settle(&run.id, Some(report));
        run.id
    }

    fn implement(&mut self) -> String {
        self.work(RoleKind::Implement, "completed")
    }

    fn fix(&mut self) -> String {
        self.work(RoleKind::Fix, "completed")
    }

    fn settle(&self, run: &str, report: Option<serde_json::Value>) {
        let outcome = match report {
            Some(report) => RunOutcome::Completed {
                report: Some(report),
            },
            None => RunOutcome::Failed {
                error: PRIVATE.into(),
            },
        };
        settle_run(&self.db, run, outcome).unwrap();
    }

    /// A round of one reviewer for each of `verdicts`, on `head`.
    async fn review_at(&self, head: Option<String>, verdicts: &[Verdict]) {
        let state = rounds::task_loop(&self.db, &self.f.recipe, &self.task(), None).unwrap();
        let ids: Vec<String> = verdicts
            .iter()
            .map(|_| uuid::Uuid::new_v4().to_string())
            .collect();
        let opened = RoundOpened {
            round: state.next_round(),
            epoch: state.epoch,
            role_id: "review".into(),
            members: ids.clone(),
            labels: vec!["m".into(); ids.len()],
            head_sha: head,
            loop_on: state.is_on(),
            ..Default::default()
        };
        claim_round(&self.db, &self.f.id, &self.t.id, &opened)
            .unwrap()
            .unwrap();
        for id in &ids {
            let req = plan(&self.f, Some(&self.task()), RoleKind::Review);
            plan_run_as(&self.db, req, id.clone()).unwrap();
            mark_running(&self.db, id, self.workspace, &format!("s-{id}")).unwrap();
        }
        // Nothing to say while they are out.
        assert_eq!(self.compared(), (Move::Wait, None));
        for (id, verdict) in ids.iter().zip(verdicts) {
            self.settle(id, review_report(*verdict));
        }
        resolve::sweep(&self.path, &self.f.id, chrono::Utc::now())
            .await
            .unwrap();
    }

    async fn review(&self, verdict: Verdict) {
        self.review_at(Some(self.head()), &[verdict]).await;
    }

    fn to(&self, stage: TaskStage) {
        if self.task().stage != stage {
            move_task(&self.db, &self.t.id, stage, None).unwrap();
        }
    }

    fn to_approval(&self) {
        if self.task().stage == TaskStage::InFlight {
            self.to(TaskStage::InReview);
        }
        self.to(TaskStage::AwaitingApproval);
    }

    /// The executor's part of an advance, up to `done` or whoever is next.
    fn advance(&self) {
        let plan = self.plan();
        let key = plan.actions.iter().find_map(|action| match action {
            NextAction::AdvanceApproved { round_key, .. } => Some(round_key.as_str()),
            _ => None,
        });
        let key = key.expect("an advance is planned");
        self.to_approval();
        if !self.f.permissions.auto_approve_tasks {
            add_owner_action(&self.db, &self.f.id, Some(&self.t.id), PRIVATE).unwrap();
        } else if self.f.permissions.merge_after_approval {
            record_ready_to_integrate(&self.db, &self.f, &self.task(), key, PRIVATE).unwrap();
        } else {
            self.to(TaskStage::Done);
        }
    }

    fn asks_owner(&self) -> bool {
        let open = self.db.list_open_factory_owner_actions(&self.f.id);
        self.task().stage == TaskStage::AwaitingApproval && !open.unwrap().is_empty()
    }

    fn approve(&self) {
        let open = self.db.list_open_factory_owner_actions(&self.f.id).unwrap();
        complete_owner_action(&self.db, &self.f.id, open[0].id, PRIVATE).unwrap();
    }

    fn request_changes(&self) {
        request_task_changes(&self.db, &self.f.id, &self.t.id, PRIVATE).unwrap();
    }

    fn answer(&self, given: LoopAnswer) {
        answer(&self.db, &self.f.id, &self.t.id, given).unwrap();
    }

    fn plan(&self) -> AdvancePlan {
        plan_next_actions(&self.db, &self.f.id, false, false).unwrap()
    }

    /// The factory's move for the task, and the difference if there is one.
    fn compared(&self) -> (Move, Option<(Move, Reason)>) {
        let plan = self.plan();
        let found = Shadow::default().compare(&self.db, &self.f.id, false, &plan);
        let mut found = found
            .unwrap()
            .into_iter()
            .filter(|d| d.task_id == self.t.id);
        let factory = planned_moves(&plan).get(self.t.id.as_str()).copied();
        let factory = factory.unwrap_or(Move::Wait);
        let difference = found.next();
        assert!(difference.iter().all(|d| d.factory == factory));
        (factory, difference.map(|d| (d.engine, d.reason)))
    }

    #[track_caller]
    fn agree(&self, on: Move) {
        assert_eq!(self.compared(), (on, None));
    }

    #[track_caller]
    fn differ(&self, factory: Move, engine: Move, reason: Reason) {
        assert_eq!(self.compared(), (factory, Some((engine, reason))));
    }
}

fn review_report(verdict: Verdict) -> Option<serde_json::Value> {
    let finding = serde_json::json!({
        "path": "a.rs", "line": 1, "priority": "P1", "scenario": PRIVATE, "fix": PRIVATE
    });
    let (verdict, blocking) = match verdict {
        Verdict::Clean => ("approve", vec![]),
        Verdict::Blocking => ("changes_requested", vec![finding]),
        Verdict::Vague => ("changes_requested", vec![]),
        Verdict::Failed => return None,
    };
    Some(serde_json::json!({
        "verdict": verdict, "blocking": blocking, "nits": [],
        "risksChecked": [], "summary": PRIVATE,
    }))
}

/// Do what the factory plans until the task is done or waits for the lead,
/// comparing before each move. The first `blocking` reviews find something,
/// and the owner answers a loop's question with `answer`. Returns the moves.
async fn run_through(
    fx: &mut Fx,
    blocking: usize,
    given: LoopAnswer,
    unreviewed: bool,
) -> Vec<Move> {
    let mut moves = Vec::new();
    let mut reviews = 0;
    let mut answers = 0;
    let mut fixed = false;
    fx.implement();
    while fx.task().stage != TaskStage::Done {
        assert!(moves.len() < 20, "never ends: {moves:?}");
        let (planned, difference) = fx.compared();
        let expected = (unreviewed && fixed && planned != Move::StartReview)
            .then_some((Move::StartReview, Reason::NotReviewed));
        assert_eq!(
            difference, expected,
            "after {moves:?} with {:?} {:?}",
            fx.f, fx.t.risk
        );
        moves.push(planned);
        match planned {
            Move::StartReview => {
                reviews += 1;
                fixed = false;
                let verdict = if reviews > blocking {
                    Verdict::Clean
                } else {
                    Verdict::Blocking
                };
                fx.review(verdict).await;
            }
            Move::StartFix => {
                fx.fix();
                fixed = true;
            }
            Move::Advance => fx.advance(),
            Move::Finish => fx.to(TaskStage::Done),
            Move::Wait => {
                let task = fx.task();
                let state = rounds::task_loop(&fx.db, &fx.f.recipe, &task, None).unwrap();
                if state.waiting_round().is_some() && answers < 2 {
                    answers += 1;
                    let again = given == LoopAnswer::RunRound && state.run_round_offered();
                    fx.answer(if again { given } else { LoopAnswer::Accept });
                } else if fx.asks_owner() {
                    fx.approve();
                } else {
                    break;
                }
            }
        }
    }
    moves
}

fn every_setting() -> Vec<Settings> {
    let risky_only = ReviewLoop {
        auto_rounds: 2,
        applies_to: LoopScope::RiskyOnly,
        ..ReviewLoop::default()
    };
    let loops = [
        None,
        looped(1, LoopThen::Ask).review_loop,
        looped(1, LoopThen::Continue).review_loop,
        looped(2, LoopThen::Ask).review_loop,
        looped(2, LoopThen::Stop).review_loop,
        looped(3, LoopThen::Continue).review_loop,
        Some(risky_only),
    ];
    let mut all = Vec::new();
    for review_loop in loops {
        for bits in 0..8 {
            all.push(Settings {
                review_loop: review_loop.clone(),
                auto_approve: bits & 1 > 0,
                lead_merges: bits & 2 > 0,
                risk: if bits & 4 > 0 {
                    TaskRisk::Risky
                } else {
                    TaskRisk::Routine
                },
            });
        }
    }
    all
}

/// Whether a fix goes to the owner with no review, the one difference on the
/// pipeline's own path.
fn fixes_go_unreviewed(s: &Settings) -> bool {
    let looped = s
        .review_loop
        .as_ref()
        .is_some_and(|l| l.applies_to == LoopScope::EveryTask || s.risk == TaskRisk::Risky);
    !looped && !s.auto_approve && s.risk == TaskRisk::Routine
}

async fn agrees_with(blocking: usize, given: LoopAnswer) -> HashSet<Move> {
    let mut seen = HashSet::new();
    for settings in every_setting() {
        let unreviewed = fixes_go_unreviewed(&settings);
        let mut fx = Fx::new(settings);
        seen.extend(run_through(&mut fx, blocking, given, unreviewed).await);
    }
    seen
}

#[tokio::test]
async fn both_planners_agree_on_a_task_that_passes_at_once() {
    let seen = agrees_with(0, LoopAnswer::Accept).await;
    for expected in [Move::StartReview, Move::Advance, Move::Wait, Move::Finish] {
        assert!(seen.contains(&expected), "{expected:?}");
    }
}

#[tokio::test]
async fn both_planners_agree_on_a_task_fixed_once() {
    assert_eq!(agrees_with(1, LoopAnswer::RunRound).await.len(), 5);
}

#[tokio::test]
async fn both_planners_agree_when_reviews_never_pass() {
    assert!(
        agrees_with(9, LoopAnswer::Accept)
            .await
            .contains(&Move::StartFix)
    );
}

#[tokio::test]
async fn both_planners_agree_on_rounds_the_owner_adds() {
    agrees_with(9, LoopAnswer::RunRound).await;
}

/// The runs, rounds and requests from before the restart do not count.
#[tokio::test]
async fn both_planners_agree_on_a_restarted_task() {
    for settings in every_setting() {
        let unreviewed = fixes_go_unreviewed(&settings);
        let mut fx = Fx::new(settings);
        fx.implement();
        fx.review(Verdict::Blocking).await;
        fx.fix();
        fx.to_approval();
        fx.request_changes();
        let (f, t) = (fx.f.id.clone(), fx.t.id.clone());
        restart_task(&fx.db, &f, &t, "again", RestartBy::Owner, Some("w1")).unwrap();
        fx.agree(Move::Wait);
        fx.workspace = "w2";
        let moves = run_through(&mut fx, 1, LoopAnswer::RunRound, unreviewed).await;
        assert_eq!(moves[0], Move::StartReview);
        assert!(moves.contains(&Move::Advance), "{moves:?}");
    }
}

#[tokio::test]
async fn what_needs_the_lead_is_no_move_for_either() {
    for settings in every_setting() {
        for status in ["blocked", "needs_decision"] {
            let mut fx = Fx::new(settings.clone());
            fx.work(RoleKind::Implement, status);
            fx.agree(Move::Wait);
            // The lead starts it once more.
            fx.implement();
            fx.agree(Move::StartReview);
            fx.review(Verdict::Failed).await;
            fx.agree(Move::Wait);
            fx.review(Verdict::Clean).await;
            fx.agree(Move::Advance);
        }
    }
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Vague).await;
    fx.agree(Move::Wait);
}

#[tokio::test]
async fn an_auto_approval_cut_short_is_taken_up_again_by_both() {
    let mut fx = Fx::new(Settings {
        lead_merges: true,
        ..auto()
    });
    fx.implement();
    fx.review(Verdict::Clean).await;
    fx.to_approval();
    fx.agree(Move::Advance);
    // Not while the lead is busy, which is no difference.
    let busy = plan_next_actions(&fx.db, &fx.f.id, true, false).unwrap();
    assert_eq!(busy.actions, []);
    let found = Shadow::default().compare(&fx.db, &fx.f.id, true, &busy);
    assert_eq!(found, Ok(vec![]));
    fx.advance();
    fx.agree(Move::Wait);
    // The merge went wrong, and the lead has it fixed.
    fx.to(TaskStage::InFlight);
    fx.fix();
    fx.agree(Move::StartReview);
}

/// Reviews from before rounds were recorded.
#[test]
fn reviews_without_a_round_count_in_both() {
    for (verdict, expected) in [
        (Verdict::Clean, Move::Advance),
        (Verdict::Blocking, Move::StartFix),
        (Verdict::Vague, Move::Wait),
    ] {
        let mut fx = Fx::new(plain());
        fx.implement();
        let run = plan_ok(&fx.db, &fx.f, Some(&fx.task()), RoleKind::Review);
        mark_running(&fx.db, &run.id, "w1", "s-old").unwrap();
        fx.settle(&run.id, review_report(verdict));
        fx.agree(expected);
    }
}

#[tokio::test]
async fn a_fix_that_waits_for_a_slot_is_the_same_move() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Blocking).await;
    let mut busy = Vec::new();
    for ws in ["w2", "w3"] {
        let other = add_task(&fx.db, &fx.f, ws);
        let run = plan_ok(&fx.db, &fx.f, Some(&other), RoleKind::Implement);
        mark_running(&fx.db, &run.id, ws, &format!("s-{ws}")).unwrap();
        busy.push(run.id);
    }
    let plan = fx.plan();
    assert_eq!(
        (plan.actions.len(), plan.deferred_suppressions.len()),
        (0, 1)
    );
    fx.agree(Move::StartFix);
    // Once its events are handled, the plan no longer mentions it.
    let events = &plan.deferred_suppressions[0].event_ids;
    crate::factory::state_machine::suppress_events(&fx.db, &fx.f.id, None, events, "queued")
        .unwrap();
    assert_eq!(fx.plan(), AdvancePlan::default());
    fx.agree(Move::Wait);
    fx.settle(&busy[0], None);
    fx.agree(Move::StartFix);
}

#[tokio::test]
async fn a_fix_that_waits_for_a_hot_file_is_the_same_move() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Blocking).await;
    let mut task = fx.task();
    task.hot_files = vec!["src/Main.rs".into()];
    fx.db.update_factory_task(&task).unwrap();
    let other = add_task_with(&fx.db, &fx.f, "o", &[], &["src/Main.rs"]);
    plan_ok(&fx.db, &fx.f, Some(&other), RoleKind::Implement);
    let events: Vec<i64> = (0..=fx.db.last_factory_event_id(&fx.f.id).unwrap()).collect();
    crate::factory::state_machine::suppress_events(&fx.db, &fx.f.id, None, &events, "queued")
        .unwrap();
    assert_eq!(fx.plan(), AdvancePlan::default());
    fx.agree(Move::Wait);
}

/// The review passed, but the lead has it worked on first.
#[tokio::test]
async fn nobody_has_a_move_while_a_run_is_out() {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Clean).await;
    fx.agree(Move::Advance);
    let run = plan_ok(&fx.db, &fx.f, Some(&fx.task()), RoleKind::Fix);
    fx.agree(Move::Wait);
    mark_running(&fx.db, &run.id, "w1", "s-out").unwrap();
    fx.agree(Move::Wait);
}

/// What holds a factory or a task back is not the engine's to judge.
#[test]
fn a_task_the_factory_holds_back_is_left_out() {
    let holds: [fn(&Fx); 4] = [
        |fx| drop(pause_factory(&fx.db, &fx.f.id).unwrap()),
        |fx| assert!(lead_hold::hold_wakes(&fx.db, &fx.f).unwrap()),
        |fx| drop(set_blocked(&fx.db, &fx.t.id, PRIVATE).unwrap()),
        |fx| {
            let mut f = fx.f.clone();
            f.budget_usd = Some(1.0);
            fx.db.update_factory(&f).unwrap();
            let run = &fx.db.list_factory_runs(&f.id).unwrap()[0];
            let session = run.chat_session_id.as_deref().unwrap();
            let spent = usage("m1", session, Some(2.0));
            fx.db.upsert_turn_usage(&spent).unwrap();
        },
    ];
    for (i, hold) in holds.into_iter().enumerate() {
        let mut fx = Fx::new(plain());
        fx.implement();
        fx.agree(Move::StartReview);
        hold(&fx);
        assert_eq!(fx.compared(), (Move::Wait, None), "hold {i}");
    }
}
