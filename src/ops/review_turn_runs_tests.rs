//! What each way a review can end is reported as.

use super::*;
use crate::agent::live_tasks::TASK_SILENCE_LIMIT;
use crate::agent::parse_stream_line;
use crate::db::NewReviewLink;
use crate::db::test_support::{make_repo, make_workspace};
use crate::ops::review_runs::ReviewRunState::{self, *};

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

    fn turn(&self, events: &[AgentEvent], waits_on_user: bool) {
        let mut turn = self.reviews.claim("s", self.now).expect("a review");
        for event in events {
            self.reviews.observe_process("s", PID, event, self.now);
            self.reviews.observe("s", &mut turn, event, self.now);
        }
        self.reviews
            .finish(&self.db, "s", turn, waits_on_user)
            .unwrap();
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
        (vec![success()], false, Finished),
        (vec![failed], false, Failed),
        (vec![limited.clone()], false, Failed),
        // An error is not a question, whatever else is open.
        (vec![limited], true, Failed),
        // The process died.
        (vec![], false, Failed),
        (vec![success()], true, Waiting),
        (vec![], true, Waiting),
    ];
    for (events, waits_on_user, expected) in cases {
        let f = Fixture::new();
        assert_eq!(f.state(), Running);
        f.turn(&events, waits_on_user);
        assert_eq!(f.state(), expected, "{events:?} {waits_on_user}");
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
    f.turn(&[success()], false);
    assert_eq!(*heard.lock().unwrap(), [Some(SHA.to_string())]);
}

#[test]
fn a_stop_is_told_from_a_failure() {
    let f = Fixture::new();
    let turn = f.reviews.claim("s", f.now).unwrap();
    f.reviews.cancel("s");
    assert_eq!(f.state(), Stopped);
    // The interrupted turn still ends.
    f.reviews.finish(&f.db, "s", turn, false).unwrap();
    assert_eq!(f.state(), Stopped);
}

#[test]
fn a_review_whose_children_work_on_is_still_running() {
    let f = Fixture::new();
    f.turn(&[child_started(), success()], false);
    assert_eq!(f.state(), Running);
    f.reviews.process_gone("s", PID);
    assert_eq!(f.state(), Failed);
}

/// Nothing happens when a child just stays silent, so the page's own call has
/// to notice.
#[test]
fn a_review_waiting_for_a_silent_child_is_given_up_on() {
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], false);
    f.reviews.drop_lost(f.now);
    assert_eq!(f.state(), Running);
    f.now += TASK_SILENCE_LIMIT;
    f.reviews.drop_lost(f.now);
    assert_eq!(f.state(), Failed);

    // The turn the CLI starts notices too.
    let mut f = Fixture::new();
    f.turn(&[child_started(), success()], false);
    f.now += TASK_SILENCE_LIMIT;
    assert!(f.reviews.claim("s", f.now).is_none());
    assert_eq!(f.state(), Failed);
}

/// A launch that is abandoned, on whatever path, does not stay "running".
#[test]
fn a_launch_that_never_happens_failed() {
    let f = Fixture::new();
    f.turn(&[success()], false);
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
