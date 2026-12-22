use super::*;
use crate::agent::live_tasks::TASK_SILENCE_LIMIT;
use crate::agent::{SubagentRunUpdate, parse_stream_line};
use crate::db::NewReviewLink;
use crate::db::test_support::{make_repo, make_workspace};

const PID: u32 = 1;
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// One review workspace with session `s`, and a clock.
struct Fixture {
    db: Database,
    reviews: ReviewCoordinator,
    now: Instant,
}

fn ev(line: &str) -> AgentEvent {
    AgentEvent::Stream(parse_stream_line(line).unwrap())
}

fn result() -> AgentEvent {
    ev(r#"{"type":"result","subtype":"success"}"#)
}

fn started(id: &str) -> AgentEvent {
    ev(&format!(
        r#"{{"type":"system","subtype":"task_started","task_id":"{id}"}}"#
    ))
}

fn ended(id: &str, status: &str) -> AgentEvent {
    ev(&format!(
        r#"{{"type":"system","subtype":"task_notification","task_id":"{id}","status":"{status}"}}"#
    ))
}

impl Fixture {
    fn new() -> Self {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        let link = NewReviewLink {
            number: 7,
            url: "https://github.com/o/r/pull/7",
            title: "T",
            head_sha: SHA,
        };
        let workspace = make_workspace("w", "r1", "review-7");
        db.insert_review_workspace(&workspace, link).unwrap();
        let f = Self {
            db,
            reviews: ReviewCoordinator::default(),
            now: Instant::now(),
        };
        f.reviews.begin("s", "w", SHA);
        f
    }

    fn claim(&self) -> Option<ReviewTurn> {
        self.reviews.claim("s", self.now)
    }

    /// An event of the turn, which the process watcher sees as well.
    fn see(&self, turn: &mut ReviewTurn, event: &AgentEvent) {
        self.between(event);
        self.reviews.observe("s", turn, event, self.now);
    }

    /// An event only the process watcher sees.
    fn between(&self, event: &AgentEvent) {
        self.reviews.observe_process("s", PID, event, self.now);
    }

    fn finish(&self, turn: ReviewTurn) -> Option<String> {
        self.reviews
            .finish(&self.db, "s", turn, false)
            .unwrap()
            .and_then(|link| link.reviewed_sha)
    }

    fn turn(&self, events: &[AgentEvent]) -> Option<String> {
        let mut turn = self.claim().expect("a review to claim");
        for event in events {
            self.see(&mut turn, event);
        }
        self.finish(turn)
    }

    fn reviewed(&self) -> Option<String> {
        self.db.review_link_row("w").unwrap().unwrap().reviewed_sha
    }

    fn busy(&self) -> bool {
        self.reviews.has_live_children("s", self.now)
    }
}

/// The in-process lock serializes the same pull request and no other.
#[tokio::test]
async fn the_lock_is_per_pull_request() {
    let coordinator = ReviewCoordinator::default();
    let held = coordinator.lock("r1", 7).await;
    let wait = std::time::Duration::from_millis(50);
    tokio::time::timeout(wait, coordinator.lock("r1", 8))
        .await
        .expect("other PR");
    tokio::time::timeout(wait, coordinator.lock("r2", 7))
        .await
        .expect("other repo");
    assert!(
        tokio::time::timeout(wait, coordinator.lock("r1", 7))
            .await
            .is_err()
    );
    drop(held);
    tokio::time::timeout(wait, coordinator.lock("r1", 7))
        .await
        .expect("released");
}

/// `reviewed_sha` moves only when a review turn finishes successfully.
#[test]
fn only_a_finished_review_is_recorded() {
    let f = Fixture::new();
    // The process died without a result.
    assert_eq!(f.turn(&[]), None);
    // Failed.
    for failed in [
        r#"{"type":"result","subtype":"error_during_execution"}"#,
        // A usage limit or a failed login.
        r#"{"type":"result","subtype":"success","is_error":true}"#,
    ] {
        f.reviews.begin("s", "w", SHA);
        // The first result decides.
        assert_eq!(f.turn(&[ev(failed), result()]), None, "{failed}");
    }
    // Stopped; the interrupted turn still reports its end.
    f.reviews.begin("s", "w", SHA);
    let mut turn = f.claim().unwrap();
    f.reviews.cancel("s");
    f.see(&mut turn, &result());
    assert_eq!(f.finish(turn), None);
    // Ended on a plan to approve or a question to answer.
    f.reviews.begin("s", "w", SHA);
    let mut turn = f.claim().unwrap();
    f.see(&mut turn, &result());
    assert!(f.reviews.finish(&f.db, "s", turn, true).unwrap().is_none());
    assert_eq!(f.reviewed(), None);
    // A turn nobody started as a review (a follow-up question).
    assert!(f.claim().is_none());
    // Finished.
    f.reviews.begin("s", "w", SHA);
    assert_eq!(f.turn(&[result()]).as_deref(), Some(SHA));
    // A failed re-review keeps the last reviewed commit.
    f.reviews.begin("s", "w", &"b".repeat(40));
    f.turn(&[]);
    assert_eq!(f.reviewed().as_deref(), Some(SHA));
}

/// A stopped review's turn can end after the next review began. It must
/// neither record the new commit nor swallow the new review.
#[test]
fn an_old_turn_cannot_finish_a_new_review() {
    let f = Fixture::new();
    let mut old = f.claim().unwrap();
    f.reviews.cancel("s");
    let two = "b".repeat(40);
    f.reviews.begin("s", "w", &two);
    f.see(&mut old, &result());
    assert_eq!(f.finish(old), None);
    let mut new = f.claim().unwrap();
    // Only one turn carries the review out.
    assert!(f.claim().is_none());
    f.see(&mut new, &result());
    assert_eq!(f.finish(new), Some(two));
}

/// The order Claude Code 2.1.355 sends for a background `Agent` call: the
/// result first, then the child's end, then a turn the CLI starts itself.
#[test]
fn a_review_is_over_only_after_the_turn_that_reads_its_children() {
    let f = Fixture::new();
    assert_eq!(f.turn(&[started("c"), result()]), None);
    assert_eq!(f.reviewed(), None);
    assert!(f.busy());
    f.between(&ended("c", "completed"));
    assert_eq!(f.reviewed(), None);
    assert_eq!(f.turn(&[result()]).as_deref(), Some(SHA));
    assert!(!f.busy());
}

/// A foreground child ends before the result, so nothing is carried over.
#[test]
fn a_child_that_ended_in_the_turn_does_not_hold_the_review_back() {
    let f = Fixture::new();
    let events = [started("c"), ended("c", "completed"), result()];
    assert_eq!(f.turn(&events).as_deref(), Some(SHA));
}

#[test]
fn every_child_must_have_reported() {
    let f = Fixture::new();
    assert_eq!(f.turn(&[started("a"), started("b"), result()]), None);
    f.between(&ended("a", "completed"));
    // The turn for `a` ends while `b` works on.
    assert_eq!(f.turn(&[result()]), None);
    assert!(f.busy());
    // It may start another child.
    f.between(&ended("b", "completed"));
    assert_eq!(f.turn(&[started("d"), result()]), None);
    f.between(&ended("d", "failed"));
    assert_eq!(f.turn(&[result()]).as_deref(), Some(SHA));
}

/// The end can reach the process watcher after the next turn began.
#[test]
fn an_end_seen_late_still_counts() {
    let f = Fixture::new();
    assert_eq!(f.turn(&[started("c"), result()]), None);
    let mut turn = f.claim().unwrap();
    f.between(&ended("c", "completed"));
    let text = ev(r#"{"type":"system","subtype":"init","session_id":"x"}"#);
    f.see(&mut turn, &text);
    f.see(&mut turn, &result());
    assert_eq!(f.finish(turn).as_deref(), Some(SHA));
}

#[test]
fn a_stop_or_a_dead_process_between_the_turns_records_nothing() {
    type End = fn(&ReviewCoordinator);
    let ends: [End; 2] = [|r| r.cancel("s"), |r| r.process_gone("s", PID)];
    for end in ends {
        let f = Fixture::new();
        f.turn(&[started("c"), result()]);
        end(&f.reviews);
        f.between(&ended("c", "stopped"));
        assert!(f.claim().is_none(), "the next turn is an ordinary one");
        assert_eq!(f.reviewed(), None);
    }
    // The children died with the process, so nothing is busy.
    let f = Fixture::new();
    f.turn(&[started("c"), result()]);
    f.reviews.process_gone("s", PID);
    assert!(!f.busy());
}

/// The app quit: what is pending is only in memory.
#[test]
fn a_quit_between_the_turns_records_nothing() {
    let mut f = Fixture::new();
    f.turn(&[started("c"), result()]);
    f.reviews = ReviewCoordinator::default();
    assert!(f.claim().is_none());
    assert_eq!(f.reviewed(), None);
}

/// A child that never reports must not keep the workspace busy for good, and
/// a review without its report is not complete.
#[test]
fn a_child_that_never_reports_is_given_up_on() {
    let mut f = Fixture::new();
    f.turn(&[started("c"), result()]);
    f.now += TASK_SILENCE_LIMIT;
    assert!(!f.busy());
    assert!(f.claim().is_none());
    assert_eq!(f.reviewed(), None);
}

/// Between the last report and the turn that reads it, a new review would be
/// taken over by that turn.
#[test]
fn the_workspace_stays_busy_until_the_report_is_read() {
    let mut f = Fixture::new();
    f.turn(&[started("c"), result()]);
    f.between(&ended("c", "completed"));
    assert!(f.busy());
    // The turn never came.
    f.now += WAKE_GRACE;
    assert!(!f.busy());
}

/// A prompt the user sends while the CLI's own turn runs takes it over.
#[test]
fn the_newest_turn_takes_a_carried_review_over() {
    let f = Fixture::new();
    f.turn(&[started("c"), result()]);
    f.between(&ended("c", "completed"));
    let mut first = f.claim().unwrap();
    let mut second = f.claim().unwrap();
    f.see(&mut first, &result());
    assert_eq!(f.finish(first), None);
    f.see(&mut second, &result());
    assert_eq!(f.finish(second).as_deref(), Some(SHA));
}

/// Children of an ordinary turn count too, and only in their own session.
#[test]
fn a_follow_up_turns_children_keep_the_workspace_busy() {
    let f = Fixture::new();
    f.turn(&[result()]);
    f.between(&started("c"));
    assert!(f.busy());
    assert!(!f.reviews.has_live_children("other", f.now));
    f.between(&ended("c", "completed"));
    assert!(!f.busy());
}

/// Codex names its children only to the process watcher.
#[test]
fn a_codex_child_holds_the_review_back() {
    let run = |status: &str| {
        AgentEvent::SubagentRun(SubagentRunUpdate {
            harness: "codex".into(),
            run_id: "c".into(),
            status: Some(status.into()),
            ..Default::default()
        })
    };
    let f = Fixture::new();
    let mut turn = f.claim().unwrap();
    f.between(&run("running"));
    f.see(&mut turn, &result());
    assert_eq!(f.finish(turn), None);
    f.between(&run("completed"));
    assert_eq!(f.turn(&[result()]).as_deref(), Some(SHA));
}
