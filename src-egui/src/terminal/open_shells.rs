//! The shells open in each workspace, the window's and paired clients' alike,
//! so that they can be ended from another thread before the workspace's code
//! is replaced. A pane belongs to the thread that draws it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use claudette::code_trust::in_use::InUse;
use claudette::process_tree::ProcessId;

#[derive(Default)]
struct State {
    closed: bool,
    process: Option<ProcessId>,
    in_use: Option<InUse>,
    /// The workspace whose worktree it starts in, when that is another one.
    entered: Option<String>,
}

struct Entry {
    workspace_id: String,
    state: Mutex<State>,
}

impl Entry {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

static OPEN: Mutex<Vec<Weak<Entry>>> = Mutex::new(Vec::new());

fn open() -> MutexGuard<'static, Vec<Weak<Entry>>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One shell, from before its environment is resolved until it is reaped.
#[derive(Clone)]
pub(crate) struct Shell(Arc<Entry>);

impl Shell {
    pub fn register(workspace_id: &str) -> Self {
        let entry = Arc::new(Entry {
            workspace_id: workspace_id.to_string(),
            state: Mutex::default(),
        });
        let mut open = open();
        open.retain(|e| e.strong_count() > 0);
        open.push(Arc::downgrade(&entry));
        Self(entry)
    }

    /// It starts in this workspace's worktree, and closes with it too.
    pub fn enters(&self, workspace_id: &str) {
        self.0.state().entered = Some(workspace_id.to_string());
    }

    /// Keep the worktree's files as they are until the shell is [`Self::gone`].
    pub fn hold(&self, in_use: InUse) {
        self.0.state().in_use = Some(in_use);
    }

    /// Start the process, unless the shell was closed while its environment
    /// was resolved: that environment is the one from before the change.
    pub fn start<T>(
        &self,
        start: impl FnOnce() -> Result<T, String>,
        pid: impl FnOnce(&T) -> Option<u32>,
    ) -> Result<T, String> {
        let mut state = self.0.state();
        if state.closed {
            return Err("This terminal was closed because the workspace's code changed".into());
        }
        let child = start()?;
        state.process = pid(&child).map(ProcessId::of);
        Ok(child)
    }

    pub fn process(&self) -> Option<ProcessId> {
        self.0.state().process
    }

    /// The process has ended, or none will start.
    pub fn gone(&self) {
        let mut state = self.0.state();
        state.process = None;
        state.in_use = None;
    }
}

/// Close every shell of the workspace, and in its worktree: one that has not started yet never
/// will. The caller ends the processes, then says they are [`Shell::gone`].
pub(crate) fn close(workspace_id: &str) -> Vec<Shell> {
    let shells: Vec<Arc<Entry>> = open().iter().filter_map(Weak::upgrade).collect();
    shells
        .into_iter()
        .filter(|shell| {
            shell.workspace_id == workspace_id
                || shell.state().entered.as_deref() == Some(workspace_id)
        })
        .map(|shell| {
            shell.state().closed = true;
            Shell(shell)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_workspace_reaches_its_running_and_its_starting_shells() {
        let (a, b) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        let (a, b) = (a.to_string(), b.to_string());
        let start = |shell: &Shell, pid: u32| shell.start(|| Ok(pid), |pid| Some(*pid));
        let pids = |shells: Vec<Shell>| -> Vec<u32> {
            shells
                .iter()
                .filter_map(|shell| Some(shell.process()?.pid))
                .collect()
        };
        let running = Shell::register(&a);
        start(&running, 11).unwrap();
        let starting = Shell::register(&a);
        let gone = Shell::register(&a);
        start(&gone, 12).unwrap();
        gone.gone();
        let other = Shell::register(&b);
        start(&other, 13).unwrap();
        assert_eq!(pids(close(&a)), [11]);
        assert!(start(&starting, 14).is_err());
        assert_eq!(pids(close(&a)), [11], "it has not ended yet");
        running.gone();
        assert!(pids(close(&a)).is_empty());
        assert_eq!(pids(close(&b)), [13]);
    }
}
