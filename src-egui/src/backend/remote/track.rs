//! What the paired machines are doing, shared by the event feed and the
//! command router: sends waiting for their reply, turns that just ended and
//! prompts waiting for an answer. Keys are tagged chat ids.
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::Instant;

use super::ids;
use crate::backend::PromptInfo;

#[derive(Default)]
pub(super) struct Track {
    pub sending: HashSet<String>,
    /// Until the chat's next turn starts.
    pub ended: HashMap<String, Instant>,
    pub prompts: HashMap<String, Vec<(PromptInfo, Instant)>>,
}

impl Track {
    /// Whether a turn ended after `since` (a snapshot or reply that old
    /// must not mark the chat as running again).
    pub fn ended_since(&self, cs: &str, since: Instant) -> bool {
        self.ended.get(cs).is_some_and(|at| *at >= since)
    }

    /// Events were lost, so an end seen here may be followed by a turn
    /// that was not: only the host's status counts again.
    pub fn doubt(&mut self, conn: &str) {
        self.ended.retain(|cs, _| !ids::on(cs, conn));
    }

    /// False when this prompt is already showing.
    pub fn prompt(&mut self, cs: &str, info: &PromptInfo) -> bool {
        let list = self.prompts.entry(cs.to_owned()).or_default();
        if list.iter().any(|(p, _)| p.tool_use_id == info.tool_use_id) {
            return false;
        }
        list.push((info.clone(), Instant::now()));
        true
    }

    pub fn pending(&self, cs: &str, tool: &str) -> Option<PromptInfo> {
        self.prompts
            .get(cs)?
            .iter()
            .find(|(p, _)| p.tool_use_id == tool)
            .map(|(p, _)| p.clone())
    }

    /// Whether the prompt was waiting (and now is not).
    pub fn resolve(&mut self, cs: &str, tool: &str) -> bool {
        let Some(list) = self.prompts.get_mut(cs) else {
            return false;
        };
        let before = list.len();
        list.retain(|(p, _)| p.tool_use_id != tool);
        before != list.len()
    }

    pub fn forget(&mut self, conn: &str) {
        self.sending.retain(|cs| !ids::on(cs, conn));
        self.ended.retain(|cs, _| !ids::on(cs, conn));
        self.prompts.retain(|cs, _| !ids::on(cs, conn));
    }
}

pub(super) fn state() -> MutexGuard<'static, Track> {
    static TRACK: LazyLock<Mutex<Track>> = LazyLock::new(Mutex::default);
    TRACK.lock().unwrap_or_else(|e| e.into_inner())
}
