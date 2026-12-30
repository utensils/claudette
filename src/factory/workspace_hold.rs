//! A factory creates a workspace (its lead's, a worker's) before any of
//! its rows name the workspace or its chat: the setup script runs in
//! between, which can take minutes. A [`WorkspaceHold`] covers that time,
//! so the new chat is the factory's from the moment it exists
//! (`Database::is_factory_chat`) and nobody but the owner can prompt it
//! remotely (`remote_access::factory_sessions`).

use std::path::{Path, PathBuf};

use crate::db::Database;

use super::Result;

/// Held from before a factory creates a workspace until a run names its
/// chat (or the creation failed). Dropping it ends the hold.
#[derive(Debug)]
#[must_use = "the hold ends when this is dropped"]
pub struct WorkspaceHold {
    db_path: PathBuf,
    id: i64,
    repository_id: String,
}

impl WorkspaceHold {
    /// Begin a hold on `repository_id`. An error must fail the creation:
    /// without the hold the new chat would be open to prompts.
    pub fn begin(db_path: &Path, repository_id: &str) -> Result<Self> {
        let id = Database::open(db_path)?.insert_factory_workspace_hold(repository_id)?;
        Ok(Self {
            db_path: db_path.to_path_buf(),
            id,
            repository_id: repository_id.to_string(),
        })
    }

    /// The repository it holds. What creates a factory's workspace takes
    /// the hold and reads the repository from it, so there is no creating
    /// one without a hold, or under another repository's.
    pub fn repository_id(&self) -> &str {
        &self.repository_id
    }
}

/// Drop every hold a previous run left behind. For the desktop app, the only
/// process that takes holds: call once when it starts, before anything can
/// create a factory workspace: a hold lives no
/// longer than the process that began it, and one a crash left would keep
/// its repository's new workspaces closed to other devices for a day.
/// Returns how many were dropped. One short write on a connection the
/// caller need not keep.
pub fn clear_at_startup(db_path: &Path) -> Result<usize> {
    Ok(Database::open(db_path)?.clear_factory_workspace_holds()?)
}

/// [`clear_at_startup`] for a process that takes no holds itself (the
/// standalone server): the desktop app may be running on the same data
/// directory and setting up a workspace now, so only holds older than an
/// hour, longer than a setup takes, are dropped.
pub fn clear_abandoned(db_path: &Path) -> Result<usize> {
    Ok(Database::open(db_path)?.clear_abandoned_factory_workspace_holds()?)
}

impl Drop for WorkspaceHold {
    fn drop(&mut self) {
        let ended =
            Database::open(&self.db_path).and_then(|db| db.delete_factory_workspace_hold(self.id));
        if let Err(e) = ended {
            // It stops counting on its own after a day.
            tracing::warn!(
                target: "claudette::factory",
                error = %e,
                "could not end a factory workspace hold"
            );
        }
    }
}
