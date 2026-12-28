//! When to look again at whose turn it is in a workspace.
//!
//! [`super::workspace_turn`] reads the turn from what is so. This module only
//! says that something may have changed, so a signal too many costs one look,
//! and one that is missing makes a bot start late, at the next look of the
//! safety net. No signal gives a turn back.
//!
//! - [`Signal::changed`] makes a workspace due. It is called when an agent
//!   does less than before, a turn that was on its way is live or failed, a
//!   run changed, or a bot was found to be done.
//! - [`Signal::take_due`] hands out each due workspace as a [`Look`]. While
//!   one is out the workspace is not handed out again; what changes meanwhile
//!   makes it due once more afterwards.
//! - **No change is lost.** A bot reads [`Signal::changes`] before it looks at
//!   who works, and that number is kept with it ([`Signal::wait`]). If it moved
//!   on by the time the bot can be tried again, [`Signal::recheck`] makes the
//!   workspace due.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::{Notify, watch};

pub(super) struct Signal {
    inner: Mutex<Inner>,
    /// A workspace became due. For the one loop that looks.
    due: Notify,
    /// Counts the turns of bots that ended.
    freed: watch::Sender<u64>,
    closed: watch::Sender<bool>,
}

#[derive(Default)]
struct Inner {
    changes: HashMap<String, u64>,
    due: HashSet<String>,
    looking: HashSet<String>,
    /// Runs that found their workspace busy.
    waiting: HashMap<String, Waiting>,
}

struct Waiting {
    workspace_id: String,
    /// [`Signal::changes`] from before the run's bot looked.
    seen: u64,
}

/// Somebody looks at this workspace, and nobody else until this is dropped.
pub(super) struct Look {
    signal: Arc<Signal>,
    pub workspace_id: String,
}

impl Drop for Look {
    fn drop(&mut self) {
        let mut inner = self.signal.lock();
        inner.looking.remove(&self.workspace_id);
        if inner.due.contains(&self.workspace_id) {
            self.signal.due.notify_one();
        }
    }
}

impl Default for Signal {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            due: Notify::new(),
            freed: watch::Sender::new(0),
            closed: watch::Sender::new(false),
        }
    }
}

impl Signal {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Call it after the change, or the look comes too early.
    pub fn changed(&self, workspace_id: &str) {
        let mut inner = self.lock();
        *inner.changes.entry(workspace_id.to_string()).or_default() += 1;
        inner.due.insert(workspace_id.to_string());
        self.due.notify_one();
    }

    pub fn changes(&self, workspace_id: &str) -> u64 {
        self.lock().changes.get(workspace_id).copied().unwrap_or(0)
    }

    /// Look at these as well, though nothing is known to have changed.
    pub fn look_at(&self, workspaces: impl IntoIterator<Item = String>) {
        self.lock().due.extend(workspaces);
        self.due.notify_one();
    }

    /// Return when a workspace may be due.
    pub async fn wait_until_due(&self) {
        self.due.notified().await;
    }

    pub fn take_due(self: &Arc<Self>) -> Vec<Look> {
        let mut inner = self.lock();
        let Inner { due, looking, .. } = &mut *inner;
        let free: Vec<_> = due.extract_if(|w| !looking.contains(w)).collect();
        looking.extend(free.iter().cloned());
        let looks = free.into_iter().map(|workspace_id| Look {
            signal: self.clone(),
            workspace_id,
        });
        looks.collect()
    }

    /// The run waits for its workspace, whose [`Self::changes`] were `seen`
    /// before that was found out. Follow it with [`Self::recheck`].
    pub fn wait(&self, run_id: &str, workspace_id: &str, seen: u64) {
        let waiting = Waiting {
            workspace_id: workspace_id.to_string(),
            seen,
        };
        self.lock().waiting.insert(run_id.to_string(), waiting);
    }

    pub fn no_longer_waits(&self, run_id: &str) {
        self.lock().waiting.remove(run_id);
    }

    /// The run can be tried again from now on: look, if something changed
    /// since its bot did.
    pub fn recheck(&self, run_id: &str) {
        let mut inner = self.lock();
        let Some(waiting) = inner.waiting.get(run_id) else {
            return;
        };
        let workspace_id = waiting.workspace_id.clone();
        if inner.changes.get(&workspace_id).copied().unwrap_or(0) != waiting.seen {
            inner.due.insert(workspace_id);
            self.due.notify_one();
        }
    }

    /// The runs that wait in the workspace, in no order.
    pub fn waiting_in(&self, workspace_id: &str) -> Vec<String> {
        let inner = self.lock();
        let here = inner.waiting.iter();
        let here = here.filter(|(_, w)| w.workspace_id == workspace_id);
        here.map(|(run, _)| run.clone()).collect()
    }

    /// The workspaces somebody waits in.
    pub fn waited_for(&self) -> HashSet<String> {
        let inner = self.lock();
        let waiting = inner.waiting.values();
        waiting.map(|w| w.workspace_id.clone()).collect()
    }

    pub fn known(&self) -> HashSet<String> {
        self.lock().changes.keys().cloned().collect()
    }

    /// Only for a workspace that was deleted.
    pub fn forget(&self, workspace_id: &str) {
        let mut inner = self.lock();
        inner.changes.remove(workspace_id);
        inner.due.remove(workspace_id);
        inner.waiting.retain(|_, w| w.workspace_id != workspace_id);
    }

    /// A bot's turn ended.
    pub fn free(&self) {
        self.freed.send_modify(|count| *count += 1);
    }

    pub fn freed(&self) -> watch::Receiver<u64> {
        self.freed.subscribe()
    }

    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    pub async fn closed(&self) {
        let mut closed = self.closed.subscribe();
        // The sender lives as long as `self`.
        let _ = closed.wait_for(|closed| *closed).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(looks: &[Look]) -> Vec<&str> {
        looks.iter().map(|l| l.workspace_id.as_str()).collect()
    }

    #[test]
    fn a_workspace_is_looked_at_by_one_at_a_time() {
        let signal = Arc::new(Signal::default());
        signal.changed("a");
        signal.changed("a");
        let first = signal.take_due();
        assert_eq!(names(&first), ["a"]);
        signal.changed("a");
        signal.changed("b");
        let other = signal.take_due();
        assert_eq!(names(&other), ["b"], "a second workspace does not wait");
        drop(first);
        assert_eq!(names(&signal.take_due()), ["a"], "it changed meanwhile");
        assert!(signal.take_due().is_empty());
    }

    #[test]
    fn many_threads_never_look_at_once() {
        let signal = Arc::new(Signal::default());
        let inside = std::sync::atomic::AtomicUsize::new(0);
        let looks = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    use std::sync::atomic::Ordering::SeqCst;
                    for _ in 0..500 {
                        signal.changed("a");
                        for look in signal.take_due() {
                            assert_eq!(inside.fetch_add(1, SeqCst), 0);
                            std::thread::yield_now();
                            inside.fetch_sub(1, SeqCst);
                            looks.fetch_add(1, SeqCst);
                            drop(look);
                        }
                    }
                });
            }
        });
        assert!(looks.into_inner() > 0);
    }

    /// Between a bot's look and the moment it counts as waiting.
    #[test]
    fn a_change_during_a_look_is_not_lost() {
        let signal = Arc::new(Signal::default());
        let seen = signal.changes("a");
        signal.changed("a");
        drop(signal.take_due());
        signal.wait("run", "a", seen);
        signal.recheck("run");
        assert_eq!(names(&signal.take_due()), ["a"]);

        // Nothing changed: no look, or it would never end.
        signal.wait("run", "a", signal.changes("a"));
        signal.recheck("run");
        assert!(signal.take_due().is_empty());
        assert_eq!(signal.waiting_in("a"), ["run"]);
        signal.no_longer_waits("run");
        assert!(signal.waited_for().is_empty());
    }
}
