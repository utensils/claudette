//! The remote connection lifecycle.
//! Only retry opening the transport. Commands on a dropped link may already
//! have taken effect and must never be replayed.
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::{AppState, RemoteCmd, cmd};

const DELAYS: [u64; 5] = [1, 2, 5, 10, 30];

#[derive(Debug, Default)]
pub(super) struct Reconnects {
    attempts: HashMap<String, Attempt>,
    /// An explicit disconnect or remove can arrive during the handshake.
    cancelled: HashSet<String>,
}

#[derive(Debug)]
struct Attempt {
    step: usize,
    /// None while the connection attempt is in flight.
    due: Option<Instant>,
}

impl Reconnects {
    pub(super) fn pending(&self, id: &str) -> bool {
        self.attempts.contains_key(id)
    }

    pub(super) fn schedule(&mut self, id: &str) {
        if crate::os::background::enabled() && !self.cancelled.contains(id) {
            self.attempts
                .entry(id.to_owned())
                .or_insert_with(|| Attempt {
                    step: 0,
                    due: Some(Instant::now() + Duration::from_secs(DELAYS[0])),
                });
        }
    }

    pub(super) fn stop(&mut self, id: &str, in_flight: bool) {
        self.attempts.remove(id);
        if in_flight {
            self.cancelled.insert(id.to_owned());
        }
    }

    /// False means this connection was superseded while the socket opened.
    pub(super) fn accept(&mut self, id: &str) -> bool {
        self.attempts.remove(id);
        !self.cancelled.remove(id)
    }

    /// Silence transient failures during backoff, and late failures after
    /// cancellation. Errors requiring a fresh pairing need user attention.
    pub(super) fn failed(&mut self, id: &str, error: &str) -> bool {
        if self.cancelled.remove(id) {
            return true;
        }
        let Some(attempt) = self.attempts.get_mut(id) else {
            return false;
        };
        if super::is_certificate_mismatch(error)
            || [
                "Authentication failed",
                "need to re-pair",
                "pair again",
                "Remote connection not found",
            ]
            .iter()
            .any(|m| error.contains(m))
        {
            self.attempts.remove(id);
            return false;
        }
        attempt.step = (attempt.step + 1).min(DELAYS.len() - 1);
        attempt.due = Some(Instant::now() + Duration::from_secs(DELAYS[attempt.step]));
        true
    }
}

/// Wake the UI for the nearest deadline. Never spin to poll a connection.
pub(super) fn tick(ctx: &egui::Context, s: &mut AppState, now: Instant) {
    let r = &mut s.remote;
    if r.reconnects.attempts.is_empty() {
        return;
    }
    let mut due = Vec::new();
    r.reconnects.attempts.retain(|id, attempt| {
        if !r
            .saved
            .iter()
            .any(|c| c.id == *id && c.has_session && c.auto_connect)
            || r.active.contains(id)
        {
            return false;
        }
        if let Some(at) = attempt.due {
            if at > now {
                ctx.request_repaint_after(at - now);
            } else if r.connecting.insert(id.clone()) {
                attempt.due = None;
                due.push(id.clone());
            }
        }
        true
    });
    for id in due {
        cmd(s, RemoteCmd::Connect { id });
    }
}
