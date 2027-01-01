//! The actions of a run that no agent carries out: commands, and source
//! control. This is the one place that does.
//!
//! Neither is ever tried twice without the owner. The engine asks them when an
//! action ends with no result, and an action that somebody claimed before and
//! did not settle is not begun again here: a command may have changed
//! anything, and a pull request may have been opened.

use super::super::event::{Action, ActionKind};
use super::{Done, Executor, reason};

impl Executor {
    /// Carry out a claimed command or source control action. `anew` is false
    /// when it was claimed before, by this app or one that is gone.
    pub(super) async fn run_action(&self, run_id: &str, action: &Action, anew: bool) -> Done {
        if !anew {
            return self.fail(run_id, &action.id, reason::INTERRUPTED);
        }
        match &action.kind {
            // To come: `Event::Finished` with the `CommandResult` as its result,
            // which `output` reads.
            ActionKind::RunCommand { .. } | ActionKind::RunScm { .. } => {
                self.fail(run_id, &action.id, reason::NOT_SUPPORTED)
            }
            _ => Ok(()),
        }
    }
}
