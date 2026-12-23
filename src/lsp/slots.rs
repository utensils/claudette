//! How many servers run at once, and how much memory they may hold together.

use std::sync::Arc;
use std::time::Instant;

use tokio::sync::mpsc;

use super::Shared;
use super::process::fresh;
use super::session::ToSession;
use crate::process_tree::memory;

struct Slot {
    key: u64,
    session: u64,
    workspace: String,
    /// Once the process is there.
    pid: Option<u32>,
    used: Instant,
    /// It was told to make room.
    leaves: bool,
    tx: mpsc::UnboundedSender<ToSession>,
}

#[derive(Default)]
pub struct Slots {
    /// From before a process starts until it is gone.
    all: Vec<Slot>,
    /// The workspace on screen.
    shown: Option<String>,
    /// Someone looks at the memory now and then.
    watched: bool,
}

impl Slot {
    fn leave(&mut self) {
        self.leaves = true;
        let _ = self.tx.send(ToSession::Rest);
    }
}

/// The right to run one server. Whoever starts the process holds it, and then
/// the process itself: a start that nobody waits for any more counts as well.
pub struct Permit {
    shared: Arc<Shared>,
    key: u64,
}

impl Permit {
    pub fn started(&self, pid: u32) {
        let mut slots = self.shared.slots();
        if let Some(s) = slots.all.iter_mut().find(|s| s.key == self.key) {
            s.pid = Some(pid);
        }
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.shared.slots().all.retain(|s| s.key != self.key);
        self.shared.freed.notify_waiters();
    }
}

impl Shared {
    fn slots(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The workspaces that have a place.
    #[cfg(test)]
    pub fn waiting(&self) -> Vec<String> {
        let slots = self.slots();
        slots.all.iter().map(|s| s.workspace.clone()).collect()
    }

    /// Make room for one more process, and wait until it is there.
    pub async fn take(
        self: &Arc<Self>,
        session: u64,
        workspace: &str,
        tx: &mpsc::UnboundedSender<ToSession>,
    ) -> Permit {
        let mut asked = None;
        loop {
            let freed = self.freed.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            {
                let mut slots = self.slots();
                if slots.all.len() < self.limits.servers {
                    let key = fresh();
                    slots.all.push(Slot {
                        key,
                        session,
                        workspace: workspace.to_owned(),
                        pid: None,
                        used: Instant::now(),
                        leaves: false,
                        tx: tx.clone(),
                    });
                    if !std::mem::replace(&mut slots.watched, true) {
                        tokio::spawn(watch(self.clone()));
                    }
                    let shared = self.clone();
                    return Permit { shared, key };
                }
                // One goes for each that comes, first one that nobody sees.
                // An earlier start of this session is over by itself.
                if !slots.all.iter().any(|s| Some(s.key) == asked) {
                    let shown = slots.shown.clone();
                    let stay = slots.all.iter_mut();
                    let stay = stay.filter(|s| !s.leaves && s.session != session);
                    let next = stay.min_by_key(|s| (Some(&s.workspace) == shown.as_ref(), s.used));
                    asked = next.map(|s| {
                        s.leave();
                        s.key
                    });
                }
            }
            freed.await;
        }
    }

    pub fn used(&self, session: u64) {
        let mut slots = self.slots();
        for s in slots.all.iter_mut().filter(|s| s.session == session) {
            s.used = Instant::now();
        }
    }

    pub fn show(&self, workspace: Option<String>) {
        self.slots().shown = workspace;
    }

    /// Stop servers of workspaces that are not on screen until the others
    /// hold no more than they may. `held`: what each holds.
    fn trim(&self, held: &[(u64, u64)]) {
        let mut slots = self.slots();
        let shown = slots.shown.clone();
        let of = |s: &Slot| held.iter().find(|h| h.0 == s.key).map_or(0, |h| h.1);
        // Those that leave already are as good as gone.
        let stay = slots.all.iter_mut().filter(|s| !s.leaves);
        let mut stay: Vec<&mut Slot> = stay.collect();
        let mut sum: u64 = stay.iter().map(|s| of(s)).sum();
        stay.sort_unstable_by_key(|s| s.used);
        for s in stay {
            if sum <= self.limits.memory {
                return;
            }
            if s.pid.is_some() && Some(&s.workspace) != shown.as_ref() {
                sum -= of(s);
                tracing::info!(
                    target: "claudette::lsp",
                    workspace = %s.workspace,
                    "language server stopped to free memory"
                );
                s.leave();
            }
        }
    }
}

/// Look at the memory while there are servers.
async fn watch(shared: Arc<Shared>) {
    loop {
        tokio::time::sleep(shared.limits.sample).await;
        let running: Vec<(u64, u32)> = {
            let mut slots = shared.slots();
            if slots.all.is_empty() {
                slots.watched = false;
                return;
            }
            let one = |s: &Slot| Some((s.key, s.pid?));
            slots.all.iter().filter_map(one).collect()
        };
        let measure = shared.limits.measure;
        let pids = running.iter().map(|r| r.1).collect::<Vec<_>>();
        let held = tokio::task::spawn_blocking(move || measure(&pids)).await;
        let keys = running.iter().map(|r| r.0);
        shared.trim(&keys.zip(held.unwrap_or_default()).collect::<Vec<_>>());
    }
}

/// A quarter of what the computer has.
pub fn most_memory() -> u64 {
    memory::total().map_or(u64::MAX, |all| all / 4)
}
