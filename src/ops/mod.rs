//! Shared command core used by every public surface of Claudette.
//!
//! Tauri commands (GUI), the WebSocket JSON-RPC handler (`claudette-server`),
//! the upcoming local-IPC handler used by the `claudette` CLI, and the CLI
//! itself in remote-driven scenarios all dispatch into this module so a single
//! implementation owns each operation.
//!
//! The pattern: each op is `(db, hooks, params) -> Result<output, OpsError>`,
//! pure with respect to the caller's process state. UI-side effects (tray
//! rebuild, notification sound, frontend events) flow through the [`OpsHooks`]
//! trait so the GUI fires real notifications, the WS server fires nothing
//! (until we wire it up), and the CLI inherits the GUI's behavior because it
//! invokes the GUI's own hook implementation over IPC.

pub mod attachments;
pub mod changes;
pub mod code_trust;
pub mod inbox;
pub mod kept_worktree;
pub mod photos;
mod review_base;
pub mod review_changes;
pub mod review_runs;
pub mod review_turns;
pub mod review_workspace;
pub mod usage;
pub mod workspace;
pub mod workspace_sleep;

use std::fmt;

/// Errors returned by ops. Each variant carries enough context for the caller
/// to render a useful message — callers convert to their own error shape
/// (`String` for Tauri commands and JSON-RPC, `anyhow::Error` for tests).
#[derive(Debug)]
pub enum OpsError {
    /// A required entity (repository, workspace, chat session) was not found.
    NotFound(String),
    /// User input failed validation (workspace name, branch prefix, etc.).
    Validation(String),
    /// A git subprocess returned an error.
    Git(crate::git::GitError),
    /// A SQLite query failed.
    Db(rusqlite::Error),
    /// A repository-level invariant was violated (e.g. uncommitted state
    /// blocking worktree creation, no commits in repo).
    Repo(String),
    /// Catch-all for unexpected errors that don't fit the categories above.
    Other(String),
    /// A factory rule refused the operation; keeps its stable `code()`.
    Factory(crate::factory::FactoryError),
}

impl fmt::Display for OpsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(msg) => write!(f, "{msg}"),
            Self::Validation(msg) => write!(f, "{msg}"),
            Self::Git(err) => write!(f, "{err}"),
            Self::Db(err) => write!(f, "{err}"),
            Self::Repo(msg) => write!(f, "{msg}"),
            Self::Other(msg) => write!(f, "{msg}"),
            Self::Factory(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for OpsError {}

impl From<crate::git::GitError> for OpsError {
    fn from(err: crate::git::GitError) -> Self {
        Self::Git(err)
    }
}

impl From<rusqlite::Error> for OpsError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(err)
    }
}

/// Why a workspace's lifecycle row changed. Hooks use this to decide what
/// to refresh — e.g. tray rebuild on Created/Archived/Restored/Deleted, but
/// not on a no-op rename in the same repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceChangeKind {
    Created,
    Archived,
    Restored,
    Deleted,
    Renamed,
    /// The workspace was put to sleep or woken. The row's `sleeping` field
    /// carries the new state.
    SleepChanged,
    /// The workspace's code was marked untrusted or allowed. The row's
    /// `code_trust` field carries the new state.
    CodeTrustChanged,
}

/// Notification events that ops fire through [`OpsHooks::notification`].
/// Mirrors the GUI's own `tray::NotificationEvent` so the lib stays free of
/// any tauri-specific types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEvent {
    Ask,
    Plan,
    Finished,
    Error,
    SessionStart,
}

/// Side-effect surface implemented by each caller of the ops layer.
///
/// All methods default to no-ops so callers that don't care (the WS server
/// today, unit tests, the CLI in remote mode) can use [`NoopHooks`] without
/// implementing anything. The GUI implements the hooks to rebuild its tray
/// and play notification sounds; the local-IPC path forwards them through
/// the same GUI-side implementation so CLI-driven actions trigger identical
/// UI feedback.
pub trait OpsHooks: Send + Sync {
    fn workspace_changed(&self, _workspace_id: &str, _kind: WorkspaceChangeKind) {}
    fn notification(&self, _event: NotificationEvent) {}
    /// Archive left this workspace's worktree, or a part of it, on disk. The
    /// user has to be told.
    fn worktree_left(
        &self,
        _workspace_id: &str,
        _workspace_name: &str,
        _left: &kept_worktree::LeftWorktree,
    ) {
    }

    /// Bulk variant for callers that perform many workspace changes in a
    /// single op (e.g. `delete_workspaces_bulk`). The default impl loops
    /// over per-row [`workspace_changed`] for hook impls that don't
    /// care; rich impls override to amortize the side effects (e.g. one
    /// tray rebuild for the whole batch instead of N).
    fn workspaces_changed_bulk(&self, workspace_ids: &[String], kind: WorkspaceChangeKind) {
        for id in workspace_ids {
            self.workspace_changed(id, kind);
        }
    }
}

/// No-op hook impl — used by the WS server and unit tests. Implements
/// [`OpsHooks`] with all methods left at their default no-op behavior.
pub struct NoopHooks;

impl OpsHooks for NoopHooks {}
