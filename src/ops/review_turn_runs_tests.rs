//! What each way a review can end is reported as.

use super::*;
use crate::agent::live_tasks::TASK_SILENCE_LIMIT;
use crate::agent::{SubagentRunUpdate, parse_stream_line};
use crate::db::NewReviewLink;
use crate::db::test_support::{make_repo, make_workspace};
use crate::ops::review_runs::ReviewRunState::{self, *};
use WaitsOn::{ChildRequest, Nothing, User};

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PID: u32 = 1;

struct Fixture {
    db: Database,
    reviews: ReviewCoordinator,
    now: Instant,
}

fn ev(line: &str) -> AgentEvent {
    AgentEvent::Stream(parse_stream_line(line).unwrap())
}

fn success() -> AgentEvent {
    ev(r#"{"type":"result","subtype":"success"}"#)
}

fn child_started() -> AgentEvent {
    ev(r#"{"type":"system","subtype":"task_started","task_id":"c"}"#)
}

fn child_ended() -> AgentEvent {
    ev(r#"{"type":"system","subtype":"task_notification","task_id":"c","status":"completed"}"#)
}

fn child_request() -> (AgentEvent, AgentEvent) {
    let line = r#"{"type":"control_request","request_id":"1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"card","input":{}}}"#;
    let resolved = AgentEvent::SubagentControlResolved {
        tool_use_id: "card".into(),
    };
    let request = AgentEvent::SubagentControl(parse_stream_line(line).unwrap());
    (request, resolved)
}

impl Fixture {
    fn new() -> Self {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
            .unwrap();
        let link = NewReviewLink {
            number: 7,
            url: "u",
            title: "T",
            head_sha: SHA,
        };
        db.insert_review_workspace(&make_workspace("w", "r1", "review-7"), link)
            .unwrap();
        let reviews = ReviewCoordinator::default();
        reviews.begin("s", "w", SHA);
        Self {
            db,
            reviews,
            now: Instant::now(),
        }
    }

    fn turn(&self, events: &[AgentEvent], waits_on: WaitsOn) {
        let mut turn = self.reviews.claim("s", self.now).expect("a review");
        for event in events {
            self.reviews.observe_process("s", PID, event, self.now);
            self.reviews.observe("s", &mut turn, event, self.now);
        }
        self.reviews
            .finish(&self.db, "s", turn, waits_on, self.now)
            .unwrap();
    }

    /// An event between turns, which only the process watcher sees.
    fn sees(&self, event: &AgentEvent) {
        self.reviews.observe_process("s", PID, event, self.now);
    }

    fn settle_after(&mut self, wait: Duration) {
        self.now += wait;
        self.reviews.settle(&self.db, self.now).unwrap();
    }

    fn reviewed(&self) -> bool {
        let link = self.db.review_link_row("w").unwrap().unwrap();
        link.reviewed_sha.as_deref() == Some(SHA)
    }

    fn state(&self) -> ReviewRunState {
        let link = self.db.review_link_row("w").unwrap().unwrap();
        self.reviews.view(link).review_run.unwrap().state
    }
}

#[test]
fn a_turn_end_says_whether_the_review_finished() {
    let failed = ev(r#"{"type":"result","subtype":"error_during_execution"}"#);
    // Claude Code reports a usage limit this way.
    let limited = ev(r#"{"type":"result","subtype":"success","is_error":true}"#);
    let cases = [
        (vec![success()], Nothing, Finished),
        (vec![failed], Nothing, Failed),
        (vec![limited.clone()], Nothing, Failed),
        // An error is not a question, whatever else is open.
        (vec![limited], User, Failed),
        // The process died.
        (vec![], Nothing, Failed),
        (vec![success()], User, Waiting),
        (vec![], User, Waiting),
    ];
    for (events, waits_on, expected) in cases {
        let f = Fixture::new();
        assert_eq!(f.state(), Running);
        f.turn(&events, waits_on);
        assert_eq!(f.state(), expected, "{events:?} {waits_on:?}");
    }
}

/// Whoever hears "finished" reads the link next.
#[test]
fn the_commit_is_recorded_before_the_run_is_reported_finished() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let mut f = Fixture::new();
    f.db = Database::open(&path).unwrap();
    f.db.insert_repository(&make_repo("r1", "/tmp/r1", "r1"))
        .unwrap();
    let link = NewReviewLink {
        number: 7,
        url: "u",
        title: "T",
        head_sha: SHA,
    };
    f.db.insert_review_workspace(&make_workspace("w", "r1", "review-7"), link)
        .unwrap();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let log = heard.clone();
    f.reviews.on_change(move |workspace_id| {
        let db = Database::open(&path).unwrap();
        let link = db.review_link_row(workspace_id).unwrap().unwrap();
        log.lock().unwrap().push(link.reviewed_sha);
    });
    f.turn(&[success()], Nothing);
    assert_eq!(*heard.lock().unwrap(), [Some(SHA.to_string())]);
}

#[test]
fn a_stop_is_told_from_a_failure() {
    let f = Fixture::new();
    let turn = f.reviews.claim("s", f.now).unwrap();
    f.reviews.cancel("s");
    assert_eq!(f.state(), Stopped);
    // The interrupted turn still ends.
    f.reviews.finish(&f.db, "s", turn, Nothing, f.now).unwrap();
    assert_eq!(f.state(), Stopped);
}

#[test]
fn a_review_whose_children_work_on_is_still_running() {
    let f = Fixture::new();
    f.turn(&[child_started(), success()], Nothing);
    assert_eq!(f.state(), Running);
    f.reviews.process_gone("s", PID);
    assert_eq!(f.state(), Failed);
}

/// Nothing happens when a child just stays silent, so it has to be looked for.
#[test]
fn a_review_waiting_for_a_silent_child_is_given_up_on() {
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], Nothing);
    f.settle_after(WAKE_GRACE * 2);
    assert_eq!(f.state(), Running);
    f.settle_after(TASK_SILENCE_LIMIT);
    assert_eq!(f.state(), Failed);

    // The turn the CLI starts notices too.
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], Nothing);
    f.now += TASK_SILENCE_LIMIT;
    assert!(f.reviews.claim("s", f.now).is_none());
    assert_eq!(f.state(), Failed);
}

const JUST_OVER: Duration = Duration::from_millis(15_001);

fn codex_child(status: &str) -> AgentEvent {
    AgentEvent::SubagentRun(SubagentRunUpdate {
        harness: "codex".into(),
        run_id: "c".into(),
        status: Some(status.into()),
        ..Default::default()
    })
}

/// Codex starts no turn when a child ends: the parent succeeded, and with the
/// last child the review is done.
#[test]
fn a_codex_review_finishes_with_its_last_child() {
    let mut f = Fixture::new();
    f.turn(&[codex_child("running"), success()], Nothing);
    f.settle_after(JUST_OVER);
    assert_eq!(f.state(), Running);
    f.sees(&codex_child("completed"));
    f.settle_after(WAKE_GRACE);
    assert_eq!(f.state(), Running, "a turn may still come");
    f.settle_after(Duration::from_millis(1));
    assert_eq!(f.state(), Finished);
    assert!(f.reviewed());
}

/// Claude Code reads its children's reports in a turn of its own. Without it
/// the review has no result.
#[test]
fn a_review_whose_reports_are_never_read_failed() {
    // The turn never came.
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], Nothing);
    f.sees(&child_ended());
    f.settle_after(JUST_OVER);
    assert_eq!(f.state(), Failed);
    assert!(!f.reviewed());

    // It came and was given up on.
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], Nothing);
    f.sees(&child_ended());
    let wake = f.reviews.claim("s", f.now).unwrap();
    f.settle_after(TASK_SILENCE_LIMIT);
    assert_eq!(f.state(), Running, "a turn runs");
    f.reviews.abandon("s", wake);
    f.settle_after(JUST_OVER);
    assert_eq!(f.state(), Failed);
}

/// A dropped observer of a turn that another one took over says nothing.
#[test]
fn only_the_newest_turn_can_be_abandoned() {
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], Nothing);
    f.sees(&child_ended());
    let first = f.reviews.claim("s", f.now).unwrap();
    let mut second = f.reviews.claim("s", f.now).unwrap();
    f.reviews.abandon("s", first);
    f.settle_after(JUST_OVER);
    f.reviews.observe("s", &mut second, &success(), f.now);
    f.reviews
        .finish(&f.db, "s", second, Nothing, f.now)
        .unwrap();
    assert_eq!(f.state(), Finished);
}

/// A child that waits for an approval reports nothing, however long the user
/// takes. The review goes on afterwards, and counts.
#[test]
fn a_child_waiting_for_an_approval_is_not_given_up_on() {
    let (request, resolved) = child_request();
    let mut f = Fixture::new();
    f.turn(&[child_started(), request, success()], ChildRequest);
    f.settle_after(TASK_SILENCE_LIMIT * 3);
    assert_eq!(f.state(), Running);
    assert!(f.reviews.has_live_children("s", f.now), "still busy");
    // The page asks again before the child has done anything.
    f.sees(&resolved);
    f.settle_after(JUST_OVER);
    assert_eq!(f.state(), Running);
    f.sees(&child_ended());
    f.turn(&[success()], Nothing);
    assert_eq!(f.state(), Finished);
    assert!(f.reviewed());
}

/// Claude Code doesn't always say which child asks.
#[test]
fn a_request_of_an_unnamed_child_holds_the_review_open() {
    let (request, resolved) = child_request();
    let mut f = Fixture::new();
    f.turn(&[request, success()], ChildRequest);
    f.settle_after(TASK_SILENCE_LIMIT * 3);
    assert_eq!(f.state(), Running);
    f.sees(&resolved);
    f.settle_after(JUST_OVER);
    assert_eq!(f.state(), Finished);
}

/// A question or a plan at the end of a turn is part of the review. What
/// follows the answer decides.
#[test]
fn a_review_that_asked_goes_on_with_the_next_turn() {
    let failed = || ev(r#"{"type":"result","subtype":"error_during_execution"}"#);
    let asked = || {
        let mut f = Fixture::new();
        f.turn(&[success()], User);
        // Nobody has to hurry, and the process may be gone by then.
        f.settle_after(TASK_SILENCE_LIMIT * 3);
        f.reviews.process_gone("s", PID);
        assert_eq!(f.state(), Waiting);
        assert!(!f.reviewed());
        f
    };
    let f = asked();
    let mut answer = f.reviews.claim("s", f.now).unwrap();
    assert_eq!(f.state(), Running);
    f.reviews.observe("s", &mut answer, &success(), f.now);
    // It asks once more.
    f.reviews.finish(&f.db, "s", answer, User, f.now).unwrap();
    assert_eq!(f.state(), Waiting);
    f.turn(&[success()], Nothing);
    assert_eq!(f.state(), Finished);
    assert!(f.reviewed());

    let f = asked();
    f.turn(&[failed()], Nothing);
    assert_eq!(f.state(), Failed);
    assert!(f.reviews.claim("s", f.now).is_none() && !f.reviewed());

    let f = asked();
    f.reviews.cancel("s");
    assert_eq!(f.state(), Stopped);
    assert!(f.reviews.claim("s", f.now).is_none() && !f.reviewed());
}

/// A launch that is abandoned, on whatever path, does not stay "running".
#[test]
fn a_launch_that_never_happens_failed() {
    let f = Fixture::new();
    f.turn(&[success()], Nothing);
    let launch = f.reviews.launch("s", "w", SHA);
    assert_eq!(f.state(), Running);
    drop(launch);
    assert_eq!(f.state(), Failed);

    let launch = f.reviews.launch("s", "w", SHA);
    f.reviews.begin("s", "w", SHA);
    launch.launched();
    assert_eq!(f.state(), Running);
    // The user can stop it before its turn starts.
    let launch = f.reviews.launch("s", "w", SHA);
    f.reviews.cancel("s");
    drop(launch);
    assert_eq!(f.state(), Stopped);
}
