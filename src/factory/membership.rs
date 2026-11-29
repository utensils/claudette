//! The app's in-memory answer to "could this chat session be part of a
//! factory?", so the hot paths of an ordinary session (Stop, turn end, an
//! attention prompt, the 30 s supervisor tick, `tools/list`) skip factory
//! bookkeeping without opening the database.
//!
//! It fails safe: every answer may be a false "yes" (the caller then takes
//! its database path, as before), never a false "no".
//! - Until [`Membership::load`] has run once, every answer is "yes".
//! - Sessions are only ever added. A session is added **before** the write
//!   that binds it to a run ([`Membership::bind`]), so no reader can see the
//!   run before the session.
//! - "A factory is open" turns on before a factory is written
//!   ([`Membership::begin_create`]) and turns off only from a database read
//!   during which no creation started or finished.
//!
//! Another process (a second app instance, the standalone server, the debug
//! seed) can write factories and runs this one never saw. The membership
//! heals: a send binds its session when the send's own factory read finds
//! an unsettled run, the UI's factory list reload refreshes it, and the
//! supervisor refreshes it every few ticks.
//!
//! No unsettled run can exist without an open factory: a factory completes
//! or archives only once every run is settled, and its lead run settles in
//! the same transaction.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};

use super::Result;
use crate::db::Database;

/// What [`Membership::load`] reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MembershipSnapshot {
    /// A factory is active or paused.
    pub open_factory: bool,
    /// Any factory run was ever written (settled ones included).
    pub any_run: bool,
    /// The chat sessions bound to an unsettled run.
    pub run_sessions: Vec<String>,
}

/// Read the [`MembershipSnapshot`]: three index reads.
pub fn snapshot(db: &Database) -> Result<MembershipSnapshot> {
    let (open_factory, any_run, run_sessions) = db.factory_membership_rows()?;
    Ok(MembershipSnapshot {
        open_factory,
        any_run,
        run_sessions,
    })
}

/// See the module docs. One per app process.
#[derive(Debug, Default)]
pub struct Membership {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    loaded: bool,
    /// Sessions that are, or once were, bound to an unsettled run.
    sessions: HashSet<String>,
    any_run: bool,
    open: bool,
    /// Bumped when a creation starts and when it ends.
    generation: u64,
    /// Creations in progress.
    creating: usize,
}

/// A factory creation in progress; see [`Membership::begin_create`].
#[must_use = "the creation counts as in progress only while this is held"]
pub struct Creating<'a>(&'a Membership);

impl Drop for Creating<'_> {
    fn drop(&mut self) {
        let mut g = self.0.lock();
        g.creating -= 1;
        g.generation += 1;
    }
}

impl Membership {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether [`Self::load`] has run. Before that every answer is "yes".
    pub fn is_loaded(&self) -> bool {
        self.lock().loaded
    }

    /// Record that `chat_session_id` is about to be bound to a run. Call it
    /// before the write that binds it.
    pub fn bind(&self, chat_session_id: &str) {
        let mut g = self.lock();
        g.sessions.insert(chat_session_id.to_string());
        g.any_run = true;
    }

    /// A factory is about to be written: from now on a factory counts as
    /// open, and a [`Self::load`] that overlaps the creation cannot turn
    /// that off.
    pub fn begin_create(&self) -> Creating<'_> {
        let mut g = self.lock();
        g.creating += 1;
        g.generation += 1;
        g.open = true;
        Creating(self)
    }

    /// Whether `chat_session_id` may have an unsettled factory run.
    pub fn may_have_run(&self, chat_session_id: &str) -> bool {
        let g = self.lock();
        !g.loaded || g.sessions.contains(chat_session_id)
    }

    /// Whether any factory may be active or paused.
    pub fn may_be_open(&self) -> bool {
        let g = self.lock();
        !g.loaded || g.open || g.creating > 0
    }

    /// Whether any session may have factory tools to list (any run was
    /// ever written, settled or not).
    pub fn may_have_any_run(&self) -> bool {
        let g = self.lock();
        !g.loaded || g.any_run
    }

    /// Load from the database: at startup, and after a factory ends (the
    /// only time "open" can turn off). Sessions and runs are merged in,
    /// never replaced.
    pub fn load(&self, db: &Database) -> Result<()> {
        self.load_with(|| snapshot(db))
    }

    /// [`Self::load`] again, if it has loaded once: picks up factories and
    /// runs another process wrote (a second app instance, the standalone
    /// server, the debug seed). Before the first load it does nothing, since
    /// every answer is already "yes".
    pub fn refresh(&self, db: &Database) -> Result<()> {
        if !self.is_loaded() {
            return Ok(());
        }
        self.load(db)
    }

    /// [`Self::load`] from any reader (tests drive the interleavings).
    pub fn load_with(&self, read: impl FnOnce() -> Result<MembershipSnapshot>) -> Result<()> {
        let generation = self.lock().generation;
        let snap = read()?;
        let mut g = self.lock();
        g.sessions.extend(snap.run_sessions);
        g.any_run |= snap.any_run;
        // A creation that started or ended during the read may not be in
        // it: keep "open" on rather than trust the read.
        let quiet = g.generation == generation && g.creating == 0;
        g.open = snap.open_factory || !quiet;
        g.loaded = true;
        Ok(())
    }
}

#[cfg(test)]
#[path = "membership/tests.rs"]
mod tests;
