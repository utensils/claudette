//! The per-session locks of whoever drives agent sessions: in memory, one
//! instance per process, never persisted.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a stop waits for a send that is starting the agent. A send
/// returns once the turn starts; environment setup (direnv, nix) can take a
/// while, but not this long.
pub const SEND_WAIT_LIMIT: Duration = Duration::from_secs(120);

/// The send and turn-end locks of every session driven so far. A lock is
/// made on first use and kept until its session is deleted. The maps' own
/// mutexes are held only to look a lock up, never across an await.
pub struct SessionLocks {
    /// One lock per session with a run, held while a turn end is
    /// acted on, so two stream loops ending on one result act in turn.
    turn_ends: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// One lock per session sent into, held from the
    /// run's status check until the send returns, so a stop can wait out
    /// a send that is starting the agent.
    sends: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// How long a stop waits for a send before it goes ahead anyway.
    pub send_wait_limit: Mutex<Duration>,
}

impl Default for SessionLocks {
    fn default() -> Self {
        Self {
            turn_ends: Mutex::default(),
            sends: Mutex::default(),
            send_wait_limit: Mutex::new(SEND_WAIT_LIMIT),
        }
    }
}

impl SessionLocks {
    /// The send lock of a session, made on first use.
    pub fn send_lock(&self, chat_session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.sends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(chat_session_id.to_string())
            .or_default()
            .clone()
    }

    /// Return once no send into the session is in flight, or
    /// after [`Self::send_wait_limit`] (a stuck send must not hold up the
    /// supervisor or a Stop for long; the stop then goes ahead as before).
    /// A session never sent into has no lock and does not wait.
    pub async fn wait_for_send(&self, chat_session_id: &str) {
        let lock = self
            .sends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(chat_session_id)
            .cloned();
        let Some(lock) = lock else { return };
        let limit = *self
            .send_wait_limit
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if tokio::time::timeout(limit, lock.lock()).await.is_err() {
            tracing::warn!(
                target: "claudette::factory",
                chat_session_id = %chat_session_id,
                "a send into this session is still starting; stopping without waiting"
            );
        }
    }

    /// Whether a send into the session is in flight.
    pub fn is_sending(&self, chat_session_id: &str) -> bool {
        let sends = self.sends.lock().unwrap_or_else(|e| e.into_inner());
        sends
            .get(chat_session_id)
            .is_some_and(|lock| lock.try_lock().is_err())
    }

    /// Every session that has a lock.
    pub fn known(&self) -> HashSet<String> {
        let mut known = HashSet::new();
        for locks in [&self.sends, &self.turn_ends] {
            let locks = locks.lock().unwrap_or_else(|e| e.into_inner());
            known.extend(locks.keys().cloned());
        }
        known
    }

    /// Forget the locks of a deleted session, but none that somebody holds or
    /// waits for: they keep the `Arc`, which can only be copied under the map's
    /// mutex.
    pub fn forget(&self, chat_session_id: &str) {
        for locks in [&self.sends, &self.turn_ends] {
            let mut locks = locks.lock().unwrap_or_else(|e| e.into_inner());
            if locks
                .get(chat_session_id)
                .is_some_and(|lock| Arc::strong_count(lock) == 1)
            {
                locks.remove(chat_session_id);
            }
        }
    }

    /// The turn-end lock of a session.
    pub fn turn_end_lock(&self, chat_session_id: &str) -> Arc<tokio::sync::Mutex<()>> {
        self.turn_ends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(chat_session_id.to_string())
            .or_default()
            .clone()
    }
}
