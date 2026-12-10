//! Workspace presence (issue #1127, relay phase 2): who is looking at a
//! workspace, typing in one of its chats, or in one of its terminals.
//!
//! Presence is small, frequent and droppable. Participants report it
//! (guests with the `presence.update` method, the host's own user through
//! the app), every report lives for a short time, and the host publishes
//! one [`PRESENCE_EVENT`] per workspace whenever what it shows changes. A
//! lost event heals itself: participants report again well within
//! [`PRESENCE_TTL`], and a participant who stops reporting expires.
//!
//! Events are per workspace and carry `workspace_id`, so the event filter
//! sends each one only to callers whose scope covers that workspace, at the
//! minimum role in [`crate::remote_access::events::REMOTE_EVENTS`].
//!
//! [`PresenceBoard`] is the state, with the clock passed in; [`PresenceHub`]
//! wraps it for a host, with a sweeper task that expires old reports.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::db::Database;
use crate::model::Author;
use crate::remote_access::{CallerContext, Role};

/// The event a host publishes with a workspace's [`WorkspacePresence`].
pub const PRESENCE_EVENT: &str = "workspace-presence";

/// The key of the host's own user.
pub const LOCAL_PARTICIPANT: &str = "local";

/// How long a report lasts. Clients report every [`REPORT_INTERVAL`].
pub const PRESENCE_TTL: Duration = Duration::from_secs(30);

/// How often a client reports while it shows a workspace.
pub const REPORT_INTERVAL: Duration = Duration::from_secs(10);

/// How long "typing" lasts after the last keystroke report.
pub const TYPING_TTL: Duration = Duration::from_secs(6);

/// How often the hub looks for expired reports, and publishes changes
/// held back by [`MIN_PUBLISH_GAP`].
const SWEEP_INTERVAL: Duration = Duration::from_secs(2);

/// The least time between two events one participant causes. A change
/// that comes sooner is published by the next sweep instead, so a caller
/// that reports in a tight loop cannot flood the event bus.
pub const MIN_PUBLISH_GAP: Duration = Duration::from_millis(250);

/// Longest workspace or chat id a report may name. Real ids are UUIDs.
pub const MAX_ID_LEN: usize = 128;

/// What a participant says it is doing, in one workspace.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PresenceReport {
    pub workspace_id: String,
    #[serde(default)]
    pub chat_session_id: Option<String>,
    #[serde(default)]
    pub typing: bool,
    #[serde(default)]
    pub in_terminal: bool,
}

impl PresenceReport {
    /// Read a report from `presence.update` params.
    pub fn from_params(params: &Value) -> Result<Self, String> {
        let mut report: PresenceReport =
            serde_json::from_value(params.clone()).map_err(|e| format!("invalid presence: {e}"))?;
        report.chat_session_id = report.chat_session_id.filter(|c| !c.is_empty());
        report.checked_shape()
    }

    /// Refuse a report with no workspace or with an over-long id.
    fn checked_shape(self) -> Result<Self, String> {
        if self.workspace_id.is_empty() {
            return Err("missing workspace_id".into());
        }
        if self.workspace_id.len() > MAX_ID_LEN
            || self
                .chat_session_id
                .as_ref()
                .is_some_and(|c| c.len() > MAX_ID_LEN)
        {
            return Err("invalid presence: id too long".into());
        }
        Ok(self)
    }

    /// Check the report against the host's database: the workspace must
    /// exist, and a chat that is not in it is dropped. Every report goes
    /// through this, the host's own user's included, so presence only ever
    /// names real workspaces and never pairs a workspace with another
    /// workspace's chat.
    pub fn checked(self, db: &Database) -> Result<Self, String> {
        let mut report = self.checked_shape()?;
        let exists = db
            .scope_workspace(&report.workspace_id)
            .map_err(|e| e.to_string())?
            .is_some();
        if !exists {
            return Err("no such workspace".into());
        }
        if let Some(chat) = report.chat_session_id.as_deref() {
            let in_workspace = db
                .scope_chat_workspace(chat)
                .map_err(|e| e.to_string())?
                .is_some_and(|ws| ws == report.workspace_id);
            if !in_workspace {
                report.chat_session_id = None;
            }
        }
        Ok(report)
    }

    /// Drop what `role` could not be doing: typing needs a role that can
    /// send prompts (Collaborator), a terminal needs Operator. `None` is
    /// the host's own user.
    pub fn clamp_to(mut self, role: Option<Role>) -> Self {
        if let Some(role) = role {
            self.typing &= role >= Role::Collaborator;
            self.in_terminal &= role >= Role::Operator;
        }
        self
    }
}

/// One participant as others see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Participant {
    /// Opaque and stable for the participant's session. `"local"` is the
    /// host's own user.
    pub key: String,
    /// `None`: the host's own user.
    pub author: Option<Author>,
    pub chat_session_id: Option<String>,
    pub typing: bool,
    pub in_terminal: bool,
}

/// Everyone present in one workspace: the [`PRESENCE_EVENT`] payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspacePresence {
    pub workspace_id: String,
    /// Sorted by key.
    pub participants: Vec<Participant>,
}

#[derive(Debug, Clone)]
struct Entry {
    author: Option<Author>,
    workspace_id: String,
    chat_session_id: Option<String>,
    typing_until: Option<Instant>,
    in_terminal: bool,
    until: Instant,
}

impl Entry {
    fn shown(&self, key: &str, now: Instant) -> Participant {
        Participant {
            key: key.to_string(),
            author: self.author.clone(),
            chat_session_id: self.chat_session_id.clone(),
            typing: self.typing_until.is_some_and(|t| t > now),
            in_terminal: self.in_terminal,
        }
    }
}

/// Presence state. Every participant is in at most one workspace.
#[derive(Debug, Default)]
pub struct PresenceBoard {
    entries: BTreeMap<String, Entry>,
    /// When each participant last caused an event ([`MIN_PUBLISH_GAP`]).
    last_publish: BTreeMap<String, Instant>,
    /// Workspaces whose change was held back, for the next sweep.
    pending: BTreeSet<String>,
}

impl PresenceBoard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.pending.is_empty()
    }

    /// What `key`'s change to `changed` publishes now: all of it, unless
    /// `key` caused an event less than [`MIN_PUBLISH_GAP`] ago, in which
    /// case it waits for [`Self::expire`].
    fn gate(&mut self, key: &str, changed: Vec<String>, now: Instant) -> Vec<String> {
        if changed.is_empty() {
            return changed;
        }
        let recent = self
            .last_publish
            .get(key)
            .is_some_and(|at| now.saturating_duration_since(*at) < MIN_PUBLISH_GAP);
        if recent {
            self.pending.extend(changed);
            return Vec::new();
        }
        self.last_publish.insert(key.to_string(), now);
        for ws in &changed {
            self.pending.remove(ws);
        }
        changed
    }

    /// Everyone in `workspace_id` at `now`.
    pub fn snapshot(&self, workspace_id: &str, now: Instant) -> WorkspacePresence {
        WorkspacePresence {
            workspace_id: workspace_id.to_string(),
            participants: self
                .entries
                .iter()
                .filter(|(_, e)| e.workspace_id == workspace_id && e.until > now)
                .map(|(k, e)| e.shown(k, now))
                .collect(),
        }
    }

    /// Record `report` from participant `key`. Returns the workspaces whose
    /// presence changed: the one reported, and the one it left, if any.
    pub fn report(
        &mut self,
        key: &str,
        author: Option<Author>,
        report: PresenceReport,
        now: Instant,
    ) -> Vec<String> {
        let before = self
            .entries
            .get(key)
            .map(|e| (e.workspace_id.clone(), e.shown(key, now)));
        let typing_until = if report.typing {
            Some(now + TYPING_TTL)
        } else {
            None
        };
        let entry = Entry {
            author,
            workspace_id: report.workspace_id,
            chat_session_id: report.chat_session_id,
            typing_until,
            in_terminal: report.in_terminal,
            until: now + PRESENCE_TTL,
        };
        let after = (entry.workspace_id.clone(), entry.shown(key, now));
        self.entries.insert(key.to_string(), entry);
        let changed = match before {
            Some(before) if before == after => Vec::new(),
            Some((old_ws, _)) if old_ws != after.0 => vec![old_ws, after.0],
            _ => vec![after.0],
        };
        self.gate(key, changed, now)
    }

    /// Participant `key` left. Returns the workspace it was in, unless
    /// that change is held back like a report's. When `key` last caused an
    /// event is kept: a participant that reports and leaves in a loop stays
    /// under [`MIN_PUBLISH_GAP`]. [`Self::expire`] forgets it later.
    pub fn leave(&mut self, key: &str, now: Instant) -> Vec<String> {
        let changed = self
            .entries
            .remove(key)
            .map(|e| vec![e.workspace_id])
            .unwrap_or_default();
        self.gate(key, changed, now)
    }

    /// Drop expired reports and stale "typing". Returns the workspaces
    /// whose presence changed.
    pub fn expire(&mut self, now: Instant) -> Vec<String> {
        let mut changed = std::mem::take(&mut self.pending);
        self.entries.retain(|_, e| {
            if e.until <= now {
                changed.insert(e.workspace_id.clone());
                return false;
            }
            if e.typing_until.is_some_and(|t| t <= now) {
                e.typing_until = None;
                changed.insert(e.workspace_id.clone());
            }
            true
        });
        // Forget when a participant last published once it is gone and the
        // gap has passed; until then it still limits that participant.
        let entries = &self.entries;
        self.last_publish.retain(|key, at| {
            entries.contains_key(key) || now.saturating_duration_since(*at) < MIN_PUBLISH_GAP
        });
        changed.into_iter().collect()
    }
}

type Publish = Box<dyn Fn(&WorkspacePresence) + Send + Sync>;

/// A host's presence: the board, a publisher for [`PRESENCE_EVENT`], and
/// a sweeper that runs while anyone is present.
pub struct PresenceHub {
    board: Mutex<PresenceBoard>,
    publish: Publish,
    sweeping: AtomicBool,
}

impl std::fmt::Debug for PresenceHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PresenceHub").finish_non_exhaustive()
    }
}

impl PresenceHub {
    /// `publish` is called with a workspace's presence whenever it
    /// changes. It must not block.
    pub fn new(publish: impl Fn(&WorkspacePresence) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            board: Mutex::new(PresenceBoard::new()),
            publish: Box::new(publish),
            sweeping: AtomicBool::new(false),
        })
    }

    fn board(&self) -> std::sync::MutexGuard<'_, PresenceBoard> {
        self.board.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn publish_changed(&self, changed: Vec<String>, now: Instant) {
        if changed.is_empty() {
            return;
        }
        let snapshots: Vec<WorkspacePresence> = {
            let board = self.board();
            changed.iter().map(|ws| board.snapshot(ws, now)).collect()
        };
        for snapshot in &snapshots {
            (self.publish)(snapshot);
        }
    }

    /// Record a report and return the reported workspace's presence. The
    /// report is checked against `db` first ([`PresenceReport::checked`]):
    /// an unknown workspace or an over-long id is refused, a chat outside
    /// the workspace dropped.
    pub fn report(
        self: &Arc<Self>,
        key: &str,
        author: Option<Author>,
        report: PresenceReport,
        db: &Database,
    ) -> Result<WorkspacePresence, String> {
        let report = report.checked(db)?;
        let now = Instant::now();
        let workspace_id = report.workspace_id.clone();
        let changed = self.board().report(key, author, report, now);
        self.publish_changed(changed, now);
        self.ensure_sweeper();
        Ok(self.board().snapshot(&workspace_id, now))
    }

    /// Participant `key` left.
    pub fn leave(self: &Arc<Self>, key: &str) {
        let now = Instant::now();
        let changed = self.board().leave(key, now);
        self.publish_changed(changed, now);
        self.ensure_sweeper();
    }

    /// Everyone in `workspace_id` now.
    pub fn snapshot(&self, workspace_id: &str) -> WorkspacePresence {
        self.board().snapshot(workspace_id, Instant::now())
    }

    /// Expire old reports every [`SWEEP_INTERVAL`] until nobody is
    /// present. Needs a Tokio runtime; without one, reports only expire
    /// as later reports arrive.
    fn ensure_sweeper(self: &Arc<Self>) {
        if self.sweeping.swap(true, Ordering::AcqRel) {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            self.sweeping.store(false, Ordering::Release);
            return;
        };
        let hub = Arc::downgrade(self);
        runtime.spawn(async move {
            loop {
                tokio::time::sleep(SWEEP_INTERVAL).await;
                let Some(hub) = hub.upgrade() else {
                    return;
                };
                let now = Instant::now();
                let changed = hub.board().expire(now);
                hub.publish_changed(changed, now);
                if hub.board().is_empty() {
                    hub.sweeping.store(false, Ordering::Release);
                    // A report may have come in after the check above.
                    if hub.board().is_empty() || hub.sweeping.swap(true, Ordering::AcqRel) {
                        return;
                    }
                }
            }
        });
    }
}

/// The participant key of a remote caller: opaque, so one guest never
/// learns another's session id, and never [`LOCAL_PARTICIPANT`].
pub fn participant_key(caller: &CallerContext) -> String {
    let digest = crate::db::sha256_hex(format!("presence:{}", caller.session_id).as_bytes());
    format!("p-{}", &digest[..16])
}

/// Serve `presence.update` and `presence.leave` for a remote caller, on
/// any host. The identity comes from `caller`, never from `params`. The
/// call already passed the role and scope checks, so the workspace is in
/// the caller's scope; [`PresenceHub::report`] checks it exists and drops
/// a chat that is not in it. A host without a database (`db` `None`)
/// serves no presence. `presence.update` answers
/// `{"you": <key>, "presence": <workspace>}`.
pub fn serve_remote_call(
    hub: &Arc<PresenceHub>,
    db: Option<&Database>,
    caller: &CallerContext,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let key = participant_key(caller);
    match method {
        "presence.update" => {
            let db = db.ok_or("presence is unavailable on this host")?;
            let report = PresenceReport::from_params(params)?.clamp_to(Some(caller.role));
            let presence = hub.report(&key, Some(Author::from_caller(caller)), report, db)?;
            Ok(json!({ "you": key, "presence": presence }))
        }
        "presence.leave" => {
            hub.leave(&key);
            Ok(json!({ "ok": true }))
        }
        _ => Err(format!("Unknown method: {method}")),
    }
}

#[cfg(test)]
mod tests;
