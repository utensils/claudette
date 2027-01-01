//! Closing a workspace nobody works in, without ending a turn that begins at
//! the same moment.
//!
//! [`WorkspaceTurns::close_if_idle`] looks behind the same door every turn
//! start goes through, and keeps the workspace closed to new turns until its
//! [`Closing`] is dropped. So a turn either began before, and the workspace
//! stays, or it is refused before anything is saved or sent for it.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

use super::{WorkspaceTurn, WorkspaceTurns, lock, recorded_editor};
use crate::db::Database;

/// Why a workspace was not closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InUse {
    /// What the caller found at work, in its words.
    Working(String),
    /// A turn is on its way.
    TurnStarting,
    /// Somebody else closes it.
    Closing,
    /// A bot or workflow run is not over.
    Run(String),
    /// It could not be found out, which must not count as idle.
    Unknown(String),
}

impl fmt::Display for InUse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Working(what) => write!(f, "{what}"),
            Self::TurnStarting => write!(f, "a turn is starting"),
            Self::Closing => write!(f, "it is being closed already"),
            Self::Run(id) => write!(f, "the bot or workflow run {id} is not over"),
            Self::Unknown(e) => write!(f, "could not tell whether it is idle: {e}"),
        }
    }
}

/// No turn starts in the workspace while this lives.
#[must_use = "turns may start again once this is dropped"]
pub struct Closing(Arc<WorkspaceTurn>);

impl fmt::Debug for Closing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Closing({})", self.0.workspace_id)
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        lock(&self.0.seen).closing = false;
        // Whoever was refused may try again.
        self.0.signal.free();
        self.0.signal.changed(&self.0.workspace_id);
    }
}

/// The bot or workflow run that is not over in the workspace, if there is one.
pub fn unfinished_run(db_path: &Path, workspace_id: &str) -> Result<(), InUse> {
    let runs = Database::open(db_path)
        .and_then(|db| db.active_workflow_runs_of_workspace(workspace_id))
        .map_err(|e| InUse::Unknown(e.to_string()))?;
    match runs.into_iter().next() {
        Some(run) => Err(InUse::Run(run)),
        None => Ok(()),
    }
}

impl WorkspaceTurns {
    /// Close the workspace to new turns if nothing works in it. `working` says
    /// what the caller knows about; it is asked after new turns are held back,
    /// so nothing can begin behind its back.
    pub async fn close_if_idle(
        &self,
        db_path: &Path,
        workspace_id: &str,
        working: impl Future<Output = Result<(), InUse>> + Send,
    ) -> Result<Closing, InUse> {
        let turn = self.of(workspace_id);
        let _door = turn.door.lock().await;
        let closing = {
            let mut seen = lock(&turn.seen);
            if seen.closing {
                return Err(InUse::Closing);
            }
            // Before the live sessions: a turn leaves these for those.
            if !seen.starting.is_empty() || !seen.reading.is_empty() {
                return Err(InUse::TurnStarting);
            }
            seen.closing = true;
            Closing(turn.clone())
        };
        working.await?;
        unfinished_run(db_path, workspace_id)?;
        // What a run that is over left running.
        let left = Database::open(db_path).and_then(|db| recorded_editor(&db, workspace_id));
        match left.map_err(|e| InUse::Unknown(e.to_string()))? {
            Some(left) => Err(InUse::Run(left.run_id)),
            None => Ok(closing),
        }
    }
}
