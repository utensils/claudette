//! Which chat turns carry out a review, and when that review is over.
//!
//! A review is over when a turn of it ends successfully with nothing left
//! running. A turn can end while child agents it started work on; the CLI then
//! starts another turn by itself when they report. The review is carried over
//! to that turn, and only its success counts. A review that is stopped, fails,
//! ends waiting for the user, or whose process or child agents die, is dropped.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::OwnedMutexGuard;

use crate::agent::live_tasks::{LiveTasks, TaskState, task_change};
use crate::agent::{AgentEvent, StreamEvent};
use crate::db::{Database, WorkspaceScmLinkRow};

/// How long after a child's report the CLI's own turn may take to start. It
/// follows within moments.
const WAKE_GRACE: Duration = Duration::from_secs(15);

/// A review that was started in a session and has not ended.
#[derive(Debug)]
struct PendingReview {
    /// The turn that carries it out, or `None` until one claims it.
    turn: Option<u64>,
    workspace_id: String,
    head_sha: String,
    /// Set once a turn of it ended with these child tasks still running.
    carried: Option<HashSet<String>>,
}

/// One turn of a review, watched to its end. Only the turn that claimed the
/// review last can finish it.
#[derive(Debug)]
pub struct ReviewTurn {
    id: u64,
    /// Child tasks of earlier turns that may still run.
    inherited: HashSet<String>,
    /// Child tasks this turn saw start and not end.
    started: HashSet<String>,
    /// Child tasks this turn saw end.
    ended: HashSet<String>,
    succeeded: Option<bool>,
}

#[derive(Default)]
struct Turns {
    last_id: u64,
    by_session: HashMap<String, PendingReview>,
    /// The child tasks of every agent process, by session and process id. Any
    /// session's, not only a review's: a follow-up turn starts children too.
    children: HashMap<(String, u32), LiveTasks>,
}

impl Turns {
    fn child_state(&self, session_id: &str, task: &str, now: Instant) -> TaskState {
        self.children
            .iter()
            .filter(|((session, _), _)| session == session_id)
            .map(|(_, tasks)| tasks.state(task, now))
            .find(|state| *state != TaskState::Unknown)
            .unwrap_or(TaskState::Unknown)
    }

    fn live_children<'a>(
        &'a self,
        session_id: &'a str,
        now: Instant,
    ) -> impl Iterator<Item = &'a str> {
        self.children
            .iter()
            .filter(move |((session, _), _)| session == session_id)
            .flat_map(move |(_, tasks)| tasks.live(now))
    }
}

type PrLocks = HashMap<(String, u64), Arc<tokio::sync::Mutex<()>>>;

/// The review turns of this process. Kept in memory on purpose: if the app
/// quits mid-review, the commit was not reviewed.
#[derive(Default)]
pub struct ReviewCoordinator {
    locks: Mutex<PrLocks>,
    turns: Mutex<Turns>,
}

/// Held from before the create until the review turn is launched.
pub struct ReviewLock(#[allow(dead_code)] OwnedMutexGuard<()>);

impl ReviewCoordinator {
    /// Wait for any other create or re-review of this pull request.
    pub async fn lock(&self, repo_id: &str, number: u64) -> ReviewLock {
        let lock = {
            let mut locks = self.locks.lock().unwrap_or_else(PoisonError::into_inner);
            // Drop the locks nobody holds or waits for.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
            locks
                .entry((repo_id.to_string(), number))
                .or_default()
                .clone()
        };
        ReviewLock(lock.lock_owned().await)
    }

    fn turns(&self) -> std::sync::MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Note that a review of `head_sha` is about to start in this session.
    pub fn begin(&self, session_id: &str, workspace_id: &str, head_sha: &str) {
        let review = PendingReview {
            turn: None,
            workspace_id: workspace_id.to_string(),
            head_sha: head_sha.to_string(),
            carried: None,
        };
        self.turns()
            .by_session
            .insert(session_id.to_string(), review);
    }

    /// The review was stopped or never started: record nothing.
    pub fn cancel(&self, session_id: &str) {
        self.turns().by_session.remove(session_id);
    }

    /// A turn starts in this session. Returns the review it carries out, if
    /// one was begun for it or carried over to it. The turn before a new
    /// review can still be winding down, so only the first turn after
    /// [`Self::begin`] gets it. A carried-over review goes to the newest turn:
    /// a prompt the user sends while the CLI's own turn runs takes that turn
    /// over.
    pub fn claim(&self, session_id: &str, now: Instant) -> Option<ReviewTurn> {
        let mut turns = self.turns();
        let review = turns.by_session.get(session_id)?;
        let mut inherited = match (&review.carried, review.turn) {
            (Some(open), _) => open.clone(),
            (None, None) => HashSet::new(),
            (None, Some(_)) => return None,
        };
        // A child that went silent never reported, so its part of the review
        // is missing.
        if inherited
            .iter()
            .any(|id| turns.child_state(session_id, id, now) == TaskState::Lost)
        {
            turns.by_session.remove(session_id);
            return None;
        }
        inherited.retain(|id| turns.child_state(session_id, id, now) != TaskState::Ended);
        inherited.extend(turns.live_children(session_id, now).map(str::to_string));
        turns.last_id += 1;
        let id = turns.last_id;
        turns.by_session.get_mut(session_id)?.turn = Some(id);
        Some(ReviewTurn {
            id,
            inherited,
            started: HashSet::new(),
            ended: HashSet::new(),
            succeeded: None,
        })
    }

    /// Follow a turn's own events, in stream order. Its first `Result`
    /// decides, with the children that run at that point. Claude Code reports a
    /// usage-limit or login failure as a "success" with `is_error`.
    pub fn observe(
        &self,
        session_id: &str,
        turn: &mut ReviewTurn,
        event: &AgentEvent,
        now: Instant,
    ) {
        if turn.succeeded.is_some() {
            return;
        }
        if let AgentEvent::Stream(StreamEvent::Result {
            subtype, is_error, ..
        }) = event
        {
            turn.succeeded = Some(subtype == "success" && *is_error != Some(true));
            // Codex reports its children to the process watcher only.
            let turns = self.turns();
            let live = turns.live_children(session_id, now);
            turn.started.extend(
                live.filter(|id| !turn.ended.contains(*id))
                    .map(str::to_string),
            );
            return;
        }
        match task_change(event) {
            Some((id, true)) => {
                turn.inherited.remove(id);
                turn.ended.remove(id);
                turn.started.insert(id.to_string());
            }
            Some((id, false)) => {
                turn.inherited.remove(id);
                turn.started.remove(id);
                turn.ended.insert(id.to_string());
            }
            // An end reported between two turns is in neither turn's events,
            // and may reach the process watcher after this turn began.
            None if !turn.inherited.is_empty() => {
                let turns = self.turns();
                turn.inherited
                    .retain(|id| turns.child_state(session_id, id, now) != TaskState::Ended);
            }
            None => {}
        }
    }

    /// The turn's event stream closed. Records the commit as reviewed and
    /// returns the updated link when the review is over; carries the review
    /// over when child tasks still run; drops it otherwise. Without a `Result`
    /// (the process died) nothing was reviewed.
    pub fn finish(
        &self,
        db: &Database,
        session_id: &str,
        turn: ReviewTurn,
        waits_on_user: bool,
    ) -> rusqlite::Result<Option<WorkspaceScmLinkRow>> {
        let review = {
            let mut turns = self.turns();
            let Some(review) = turns
                .by_session
                .get_mut(session_id)
                .filter(|review| review.turn == Some(turn.id))
            else {
                return Ok(None);
            };
            let succeeded = turn.succeeded == Some(true) && !waits_on_user;
            let open: HashSet<String> = turn.inherited.into_iter().chain(turn.started).collect();
            if succeeded && !open.is_empty() {
                review.carried = Some(open);
                return Ok(None);
            }
            turns.by_session.remove(session_id).filter(|_| succeeded)
        };
        match review {
            Some(review) => db.mark_reviewed(&review.workspace_id, &review.head_sha),
            None => Ok(None),
        }
    }

    /// An event of an agent process, in or between turns.
    pub fn observe_process(&self, session_id: &str, pid: u32, event: &AgentEvent, now: Instant) {
        if task_change(event).is_some() {
            self.turns()
                .children
                .entry((session_id.to_string(), pid))
                .or_default()
                .observe(event, now);
        }
    }

    /// An agent process is gone, and its child tasks with it. A review that
    /// waited for them can't be completed any more.
    pub fn process_gone(&self, session_id: &str, pid: u32) {
        let mut turns = self.turns();
        turns.children.remove(&(session_id.to_string(), pid));
        if turns
            .by_session
            .get(session_id)
            .is_some_and(|review| review.carried.is_some())
        {
            turns.by_session.remove(session_id);
        }
    }

    /// Whether a child task works in this session, in a turn or between turns,
    /// or has just reported to a review that waits for it: the CLI is about to
    /// start the turn that reads the report.
    pub fn has_live_children(&self, session_id: &str, now: Instant) -> bool {
        let turns = self.turns();
        if turns.live_children(session_id, now).next().is_some() {
            return true;
        }
        let carried = turns
            .by_session
            .get(session_id)
            .is_some_and(|review| review.carried.is_some());
        carried
            && turns.children.iter().any(|((session, _), tasks)| {
                session == session_id && tasks.ended_within(WAKE_GRACE, now)
            })
    }
}

#[cfg(test)]
#[path = "review_turns_tests.rs"]
mod tests;
