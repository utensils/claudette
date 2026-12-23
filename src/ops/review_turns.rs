//! Which chat turns carry out a review, and when that review is over.
//!
//! A review is over when a turn of it ends successfully with nothing left
//! running. A turn can end while child agents it started work on; the CLI then
//! starts another turn by itself when they report. The review is carried over
//! to that turn, and only its success counts. Likewise a review whose turn ends
//! on a question or a plan goes on with the next turn. Codex starts no turn by
//! itself, so there the review is over once the children are
//! ([`ReviewCoordinator::settle`]). A review that is stopped, fails, or whose
//! process or child agents die, is dropped.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::OwnedMutexGuard;

use crate::agent::live_tasks::{LiveTasks, TASK_SILENCE_LIMIT, TaskState, task_change};
use crate::agent::{AgentEvent, StreamEvent};
use crate::db::{Database, WorkspaceScmLinkRow};

use super::review_runs::{ReviewLinkView, ReviewRunState, ReviewRuns};

/// How long after a child's report the CLI's own turn may take to start. It
/// follows within moments.
pub const WAKE_GRACE: Duration = Duration::from_secs(15);

/// A review that was started in a session and has not ended.
#[derive(Debug)]
struct PendingReview {
    /// The turn that carries it out, or `None` until one claims it.
    turn: Option<u64>,
    workspace_id: String,
    head_sha: String,
    /// Its entry in [`ReviewRuns`].
    run: u64,
    /// Set once a turn of it ended without ending the review.
    carried: Option<Carried>,
    /// The claimed turn has not ended yet.
    turn_active: bool,
}

/// What a review that outlived its turn waits for.
#[derive(Debug)]
struct Carried {
    /// Child tasks that still ran.
    open: HashSet<String>,
    /// The turn ended on a question or a plan, so only another turn goes on.
    asked: bool,
    since: Instant,
    /// A later turn was given up on before it ended.
    abandoned: bool,
}

/// Who has to answer something when a turn ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitsOn {
    Nothing,
    /// The user, on a request of a child task. The child goes on by itself.
    ChildRequest,
    /// The user, on the turn's own question or plan.
    User,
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

    fn tasks<'a>(&'a self, session_id: &'a str) -> impl Iterator<Item = &'a LiveTasks> {
        self.children
            .iter()
            .filter(move |((session, _), _)| session == session_id)
            .map(|(_, tasks)| tasks)
    }

    /// How a carried-over review that nothing will carry on ended, or `None`
    /// while something still may.
    fn idle_end(
        &self,
        session_id: &str,
        review: &PendingReview,
        now: Instant,
    ) -> Option<ReviewRunState> {
        let carried = review.carried.as_ref()?;
        if review.turn_active
            || carried.asked
            || self.tasks(session_id).any(LiveTasks::waits_for_user)
        {
            return None;
        }
        let mut wakes_parent = carried.abandoned;
        let mut last_end = carried.since;
        for id in &carried.open {
            match self.child_state(session_id, id, now) {
                TaskState::Lost => return Some(ReviewRunState::Failed),
                TaskState::Live => return None,
                TaskState::Unknown => {
                    let silent = now.saturating_duration_since(carried.since);
                    return (silent >= TASK_SILENCE_LIMIT).then_some(ReviewRunState::Failed);
                }
                TaskState::Ended => {}
            }
            for tasks in self.tasks(session_id) {
                wakes_parent |= tasks.wakes_parent(id);
                last_end = last_end.max(tasks.ended_at(id).unwrap_or(last_end));
            }
        }
        // One started since then holds it back as well.
        if self.live_children(session_id, now).next().is_some()
            || now.saturating_duration_since(last_end) <= WAKE_GRACE
        {
            return None;
        }
        Some(if wakes_parent {
            ReviewRunState::Failed
        } else {
            ReviewRunState::Finished
        })
    }
}

type PrLocks = HashMap<(String, u64), Arc<tokio::sync::Mutex<()>>>;

/// The review turns of this process. Kept in memory on purpose: if the app
/// quits mid-review, the commit was not reviewed.
#[derive(Default)]
pub struct ReviewCoordinator {
    locks: Mutex<PrLocks>,
    turns: Mutex<Turns>,
    runs: ReviewRuns,
}

/// A review being launched, already shown as running. Dropped before
/// [`Self::launched`], the review failed.
pub struct ReviewLaunch<'a> {
    reviews: &'a ReviewCoordinator,
    session_id: String,
    launched: bool,
}

impl ReviewLaunch<'_> {
    pub fn launched(mut self) {
        self.launched = true;
    }
}

impl Drop for ReviewLaunch<'_> {
    fn drop(&mut self) {
        if !self.launched {
            self.reviews
                .drop_review(&self.session_id, ReviewRunState::Failed);
        }
    }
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

    /// Call `listener` with the workspace id whenever a review starts or ends.
    pub fn on_change(&self, listener: impl Fn(&str) + Send + Sync + 'static) {
        self.runs.on_change(Box::new(listener));
    }

    /// The link with what became of the workspace's last review.
    pub fn view(&self, link: WorkspaceScmLinkRow) -> ReviewLinkView {
        self.runs.view(link)
    }

    /// Show a review as running from here on, before the setup and launch that
    /// lead up to its turn. One left over in the session is over.
    pub fn launch(&self, session_id: &str, workspace_id: &str, head_sha: &str) -> ReviewLaunch<'_> {
        self.drop_review(session_id, ReviewRunState::Failed);
        self.runs.start(session_id, workspace_id, head_sha);
        ReviewLaunch {
            reviews: self,
            session_id: session_id.to_string(),
            launched: false,
        }
    }

    /// Note that a review of `head_sha` is about to start in this session.
    pub fn begin(&self, session_id: &str, workspace_id: &str, head_sha: &str) {
        let run = self.runs.start(session_id, workspace_id, head_sha);
        let review = PendingReview {
            turn: None,
            workspace_id: workspace_id.to_string(),
            head_sha: head_sha.to_string(),
            run,
            carried: None,
            turn_active: false,
        };
        self.turns()
            .by_session
            .insert(session_id.to_string(), review);
    }

    /// The user stopped the session: record nothing.
    pub fn cancel(&self, session_id: &str) {
        self.drop_review(session_id, ReviewRunState::Stopped);
    }

    fn drop_review(&self, session_id: &str, state: ReviewRunState) {
        self.turns().by_session.remove(session_id);
        self.runs.end_in_session(session_id, state);
    }

    /// End the reviews nothing will carry on: no turn runs, the user is asked
    /// nothing, and no child task works any more. Such a review
    ///
    /// - finished when every child ended and their CLI starts no turn for it
    ///   (Codex): its last turn succeeded, and nothing is left to do;
    /// - failed when a child went silent, or when the turn that should have
    ///   read the reports (Claude Code) never came or never ended.
    pub fn settle(&self, db: &Database, now: Instant) -> rusqlite::Result<()> {
        let settled: Vec<(PendingReview, ReviewRunState)> = {
            let mut turns = self.turns();
            let sessions: Vec<(String, ReviewRunState)> = turns
                .by_session
                .iter()
                .filter_map(|(session, review)| {
                    let end = turns.idle_end(session, review, now)?;
                    Some((session.clone(), end))
                })
                .collect();
            sessions
                .into_iter()
                .filter_map(|(session, end)| Some((turns.by_session.remove(&session)?, end)))
                .collect()
        };
        for (review, end) in settled {
            self.close(db, review, end)?;
        }
        Ok(())
    }

    /// Settle a review that is no longer pending.
    fn close(
        &self,
        db: &Database,
        review: PendingReview,
        end: ReviewRunState,
    ) -> rusqlite::Result<Option<WorkspaceScmLinkRow>> {
        if end != ReviewRunState::Finished {
            self.runs.set(review.run, end);
            return Ok(None);
        }
        // Recorded first: whoever hears that the run finished reads the link.
        let link = db.mark_reviewed(&review.workspace_id, &review.head_sha);
        let end = if link.is_ok() {
            end
        } else {
            ReviewRunState::Failed
        };
        self.runs.set(review.run, end);
        link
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
            (Some(carried), _) => carried.open.clone(),
            (None, None) => HashSet::new(),
            (None, Some(_)) => return None,
        };
        // A child that went silent never reported, so its part of the review
        // is missing.
        if inherited
            .iter()
            .any(|id| turns.child_state(session_id, id, now) == TaskState::Lost)
        {
            let run = review.run;
            turns.by_session.remove(session_id);
            drop(turns);
            self.runs.set(run, ReviewRunState::Failed);
            return None;
        }
        inherited.retain(|id| turns.child_state(session_id, id, now) != TaskState::Ended);
        inherited.extend(turns.live_children(session_id, now).map(str::to_string));
        turns.last_id += 1;
        let id = turns.last_id;
        let review = turns.by_session.get_mut(session_id)?;
        review.turn = Some(id);
        review.turn_active = true;
        if let Some(carried) = review.carried.as_mut() {
            carried.open = inherited.clone();
            // A turn after a question is the answer.
            carried.asked = false;
            carried.abandoned = false;
        }
        let run = review.run;
        drop(turns);
        self.runs.set(run, ReviewRunState::Running);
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
    /// over when child tasks still run or the user has to answer first; drops
    /// it otherwise. A turn without a `Result` whose process died reviewed
    /// nothing, unless it was waiting for an answer.
    pub fn finish(
        &self,
        db: &Database,
        session_id: &str,
        turn: ReviewTurn,
        waits_on: WaitsOn,
        now: Instant,
    ) -> rusqlite::Result<Option<WorkspaceScmLinkRow>> {
        let ended_well = match turn.succeeded {
            Some(succeeded) => succeeded,
            None => waits_on == WaitsOn::User,
        };
        let (review, end) = {
            let mut turns = self.turns();
            let Some(review) = turns
                .by_session
                .get_mut(session_id)
                .filter(|review| review.turn == Some(turn.id))
            else {
                return Ok(None);
            };
            let open: HashSet<String> = turn.inherited.into_iter().chain(turn.started).collect();
            if ended_well && (waits_on != WaitsOn::Nothing || !open.is_empty()) {
                let asked = waits_on == WaitsOn::User;
                review.turn_active = false;
                review.carried = Some(Carried {
                    open,
                    asked,
                    since: now,
                    abandoned: false,
                });
                let run = review.run;
                drop(turns);
                if asked {
                    self.runs.set(run, ReviewRunState::Waiting);
                }
                return Ok(None);
            }
            let Some(review) = turns.by_session.remove(session_id) else {
                return Ok(None);
            };
            let end = if ended_well {
                ReviewRunState::Finished
            } else {
                ReviewRunState::Failed
            };
            (review, end)
        };
        self.close(db, review, end)
    }

    /// Nobody watches this turn any more, though it may not have ended. A
    /// review it was the first turn of is lost; one that was carried over to
    /// it can still go on in another turn, until [`Self::settle`].
    pub fn abandon(&self, session_id: &str, turn: ReviewTurn) {
        let lost = {
            let mut turns = self.turns();
            let Some(review) = turns
                .by_session
                .get_mut(session_id)
                .filter(|review| review.turn == Some(turn.id))
            else {
                return;
            };
            review.turn_active = false;
            if let Some(carried) = review.carried.as_mut() {
                carried.abandoned = true;
                return;
            }
            turns.by_session.remove(session_id)
        };
        if let Some(review) = lost {
            self.runs.set(review.run, ReviewRunState::Failed);
        }
    }

    /// An event of an agent process, in or between turns.
    pub fn observe_process(&self, session_id: &str, pid: u32, event: &AgentEvent, now: Instant) {
        let request = matches!(
            event,
            AgentEvent::SubagentControl(_) | AgentEvent::SubagentControlResolved { .. }
        );
        let task = task_change(event).is_some();
        // Every event of every chat comes by here.
        if !task && !request {
            return;
        }
        let mut turns = self.turns();
        let process = (session_id.to_string(), pid);
        if task || matches!(event, AgentEvent::SubagentControl(_)) {
            turns
                .children
                .entry(process)
                .or_default()
                .observe(event, now);
        } else if let Some(tasks) = turns.children.get_mut(&process) {
            // A resolved request, which must not bring a gone process back.
            tasks.observe(event, now);
        }
    }

    /// An agent process is gone, and its child tasks with it. A review that
    /// waited for them can't be completed any more. One that waits for an
    /// answer can: the next turn starts another process.
    pub fn process_gone(&self, session_id: &str, pid: u32) {
        let mut turns = self.turns();
        turns.children.remove(&(session_id.to_string(), pid));
        if turns.by_session.get(session_id).is_some_and(|review| {
            review.carried.as_ref().is_some_and(|carried| {
                !carried.open.is_empty() || !(carried.asked || review.turn_active)
            })
        }) && let Some(review) = turns.by_session.remove(session_id)
        {
            drop(turns);
            self.runs.set(review.run, ReviewRunState::Failed);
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

#[cfg(test)]
#[path = "review_turn_runs_tests.rs"]
mod run_tests;
