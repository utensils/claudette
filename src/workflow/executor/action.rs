//! Carrying out a step that no bot does. For a command see
//! [`super::command`], and for a pull request [`super::pull_request`].

use super::super::event::{Action, ActionKind};
use super::runtime::Busy;
use super::{Done, Executor, pull_request, reason};

impl Executor {
    /// Carry out a claimed command or source control action. `anew` is false
    /// when it was claimed before, by this app or one that is gone.
    pub(super) async fn run_action(
        &self,
        run_id: &str,
        action: &Action,
        anew: bool,
        busy: &Busy<'_>,
    ) -> Done {
        match &action.kind {
            ActionKind::RunCommand { run } if anew => {
                self.begin_command(run_id, action, run, busy).await
            }
            ActionKind::RunCommand { .. } => self.interrupted_command(run_id, action).await,
            // Begun before or not, it finds out itself how far it is.
            ActionKind::RunScm { action: what } if pull_request::can_do(what) => {
                self.begin_pull_request(run_id, action, busy).await
            }
            // A later version may have begun it.
            _ if !anew => self.fail(run_id, &action.id, reason::INTERRUPTED),
            ActionKind::RunScm { .. } => self.fail(run_id, &action.id, reason::NOT_SUPPORTED),
            _ => Ok(()),
        }
    }
}
