//! The review a chat turn carries out, watched to its end. The rules are
//! core's, in `claudette::ops::review_turns`.

use std::time::{Duration, Instant};

use claudette::agent::AgentEvent;
use claudette::agent::live_tasks::task_change;
use claudette::ops::review_turns::{self, WAKE_GRACE, WaitsOn};

use super::state::REVIEWS;
use crate::backend::agent_runtime::Runtime;
use crate::backend::{Worker, spawn_detached, with_db};

/// A little over the time a review waits for the turn that reads a report.
const SETTLE_AFTER: Duration = WAKE_GRACE.saturating_add(Duration::from_secs(1));

#[derive(Debug)]
pub(crate) struct ReviewTurn {
    session: String,
    /// Taken when the turn ends.
    turn: Option<review_turns::ReviewTurn>,
}

/// Dropped without an end: a turn that got stuck, or that another loop took
/// over.
impl Drop for ReviewTurn {
    fn drop(&mut self) {
        if let Some(turn) = self.turn.take() {
            REVIEWS.abandon(&self.session, turn);
        }
    }
}

impl ReviewTurn {
    pub(crate) fn claim(chat_session_id: &str) -> Option<Self> {
        let turn = REVIEWS.claim(chat_session_id, Instant::now())?;
        Some(Self {
            session: chat_session_id.to_string(),
            turn: Some(turn),
        })
    }

    pub(crate) fn observe(&mut self, event: &AgentEvent) {
        if let Some(turn) = self.turn.as_mut() {
            REVIEWS.observe(&self.session, turn, event, Instant::now());
        }
    }

    /// The turn's event stream closed, or its agent is `gone`: then nobody can
    /// answer what it asked. Settles the review in the background; never blocks
    /// the stream.
    pub(crate) fn finish(mut self, w: &Worker, gone: bool) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        let (w, session) = (w.clone(), self.session.clone());
        // Now: the caller drops the prompts the turn left behind next.
        let waits = if gone {
            WaitsOn::Nothing
        } else {
            waits_on(&w.runtime, &session)
        };
        spawn_detached(async move {
            let id = session.clone();
            let recorded = with_db(&w, move |db| {
                REVIEWS
                    .finish(db, &id, turn, waits, Instant::now())
                    .map_err(|e| e.to_string())
            })
            .await;
            if let Err(error) = recorded {
                tracing::error!(
                    target: "claudette::workspace",
                    chat_session_id = %session,
                    %error,
                    "could not record the reviewed commit"
                );
            }
        });
    }
}

/// Whether the session stopped on a plan to approve or a question to answer:
/// its turn has only paused, however its `Result` reads.
fn waits_on(runtime: &Runtime, session: &str) -> WaitsOn {
    match runtime.pending_owners(session) {
        (true, _) => WaitsOn::User,
        (false, true) => WaitsOn::ChildRequest,
        (false, false) => WaitsOn::Nothing,
    }
}

/// An event of a chat's agent process, in or between turns.
pub(crate) fn observe_process(w: &Worker, chat_session_id: &str, pid: u32, event: &AgentEvent) {
    REVIEWS.observe_process(chat_session_id, pid, event, Instant::now());
    // A child task ended: once its CLI had time to start a turn for it, settle
    // the review that waited, whether or not the project page is open.
    if !matches!(task_change(event), Some((_, false))) {
        return;
    }
    let w = w.clone();
    spawn_detached(async move {
        tokio::time::sleep(SETTLE_AFTER).await;
        let settled = with_db(&w, |db| {
            REVIEWS
                .settle(db, Instant::now())
                .map_err(|e| e.to_string())
        });
        if let Err(error) = settled.await {
            tracing::warn!(target: "claudette::workspace", %error, "could not settle a review");
        }
    });
}

#[cfg(test)]
pub(in crate::backend) fn has_live_children(chat_session_id: &str) -> bool {
    REVIEWS.has_live_children(chat_session_id, Instant::now())
}

pub(crate) fn process_gone(chat_session_id: &str, pid: u32) {
    REVIEWS.process_gone(chat_session_id, pid);
}

/// The user stopped the session: whatever its turn still reports, the review
/// did not finish.
pub(crate) fn on_user_stop(chat_session_id: &str) {
    REVIEWS.cancel(chat_session_id);
}
