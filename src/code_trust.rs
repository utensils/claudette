//! The untrusted-code gate.
//!
//! A workspace made from a stranger's commits (a fork PR, or a PR whose fork
//! status is unknown) is *untrusted* until the user allows it. While it is,
//! nothing from the worktree's own files may run: no setup or archive script,
//! no env provider, no project config of an agent CLI, no MCP server started
//! inside the worktree, no git hook.
//!
//! The state lives in two places, and a gate treats the workspace as
//! untrusted when **either** says so:
//!
//! - `workspaces.code_trust` is what the user sees and changes
//!   ([`for_workspace`]). A read error, a missing row or an unknown value all
//!   mean untrusted.
//! - A marker file in the worktree's git directory (`.git/worktrees/<name>/`,
//!   never part of a checkout) is what code that only knows a path reads
//!   ([`trust_at`]): git calls, agent spawns, plugins. It is written before
//!   the first file is checked out, so the gate covers `git worktree add`.
//!
//! Change the state only through [`crate::ops::code_trust`], which keeps the
//! two in step. [`agent`] and [`git_guard`] hold what the gate does to agent
//! launches and git commands.

pub mod agent;
mod entered;
pub mod git_guard;
pub mod in_use;
pub use entered::{entered, entered_workspace};

use std::io;
use std::path::{Path, PathBuf};

use crate::db::Database;
use crate::env_provider::ResolvedEnv;
use crate::env_provider::types::EnvMap;
use crate::model::CodeTrust;

/// Marker file name inside the worktree's git directory.
const MARKER: &str = "claudette-untrusted";

/// Set in the env of every process started in an untrusted workspace. Also
/// how a [`ResolvedEnv`] tells an agent spawn what the database said.
pub const ENV_UNTRUSTED: &str = "CLAUDETTE_CODE_UNTRUSTED";

/// The error string on an env-provider source the gate skipped. Must not
/// match `env_provider::is_trust_error_str`: that would offer the
/// "Trust" button this gate is meant to hold back.
pub const SOURCE_BLOCKED: &str = "code-blocked";

/// The git directory `dir` points at, when `dir` itself holds a `.git`.
/// `Err` when there is a `.git` that can't be understood.
fn git_dir_of(dir: &Path) -> io::Result<Option<PathBuf>> {
    let dot_git = dir.join(".git");
    let meta = match std::fs::symlink_metadata(&dot_git) {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if !meta.is_file() {
        return Ok(Some(dot_git));
    }
    let text = std::fs::read_to_string(&dot_git)?;
    let target = text
        .strip_prefix("gitdir:")
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unreadable .git file"))?;
    // `join` keeps an absolute target as is.
    Ok(Some(dir.join(target)))
}

/// Whether the code at `path` may run, from the marker alone. Looks at every
/// enclosing git directory along both the lexical path and its canonical target
/// (so relative paths or symlinks into an untrusted worktree cannot bypass the
/// marker). Any read error means untrusted.
pub fn trust_at(path: &Path) -> CodeTrust {
    let check = |p: &Path| {
        for dir in p.ancestors() {
            let git_dir = match git_dir_of(dir) {
                Ok(Some(git_dir)) => git_dir,
                Ok(None) => continue,
                Err(e) => return unreadable(dir, &e),
            };
            match git_dir.join(MARKER).try_exists() {
                Ok(false) => {}
                Ok(true) => return CodeTrust::Untrusted,
                Err(e) => return unreadable(dir, &e),
            }
        }
        CodeTrust::Trusted
    };
    if check(path) == CodeTrust::Untrusted {
        return CodeTrust::Untrusted;
    }
    if let Ok(canon) = std::fs::canonicalize(path)
        && canon != path
    {
        return check(&canon);
    }
    CodeTrust::Trusted
}

fn unreadable(dir: &Path, error: &io::Error) -> CodeTrust {
    tracing::warn!(
        target: "claudette::code_trust",
        dir = %dir.display(),
        %error,
        "could not read the untrusted-code marker; treating the code as untrusted"
    );
    CodeTrust::Untrusted
}

/// Whether the gate opened or closed since a process got `spawned` as its env.
/// It then has to restart, whatever else it is busy with.
pub fn gate_moved(spawned: &EnvMap, current: &EnvMap) -> bool {
    spawned.contains_key(ENV_UNTRUSTED) != current.contains_key(ENV_UNTRUSTED)
}

/// Write the marker for a worktree, and end the language servers that run
/// there. Idempotent.
pub fn write_marker(worktree: &Path) -> io::Result<()> {
    let none = || io::Error::new(io::ErrorKind::NotFound, "not a git worktree");
    let git_dir = git_dir_of(worktree).and_then(|dir| dir.ok_or_else(none));
    let written = git_dir.and_then(|dir| {
        std::fs::write(
            dir.join(MARKER),
            "Claudette runs no code from this worktree until you allow it.\n",
        )
    });
    // Also when it could not be written.
    crate::lsp::stop_at(worktree);
    written
}

/// Remove the marker. Fine when there is none, or no worktree any more.
pub(crate) fn clear_marker(worktree: &Path) -> io::Result<()> {
    let Some(git_dir) = git_dir_of(worktree)? else {
        return Ok(());
    };
    match std::fs::remove_file(git_dir.join(MARKER)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The stored state of a workspace, failing closed. An untrusted worktree
/// whose marker went missing gets it back, so path-only gates agree again.
pub fn for_workspace(db: &Database, workspace_id: &str) -> CodeTrust {
    match db.workspace_code_trust(workspace_id) {
        Ok(Some((trust, worktree))) => {
            if trust.is_untrusted()
                && let Some(worktree) = worktree.as_deref().map(Path::new)
                && worktree.exists()
                && let Err(error) = write_marker(worktree)
            {
                tracing::warn!(
                    target: "claudette::code_trust",
                    workspace_id,
                    %error,
                    "could not restore the untrusted-code marker"
                );
            }
            trust
        }
        Ok(None) => CodeTrust::Untrusted,
        Err(error) => {
            tracing::warn!(
                target: "claudette::code_trust",
                workspace_id,
                %error,
                "could not read code_trust; treating the workspace as untrusted"
            );
            CodeTrust::Untrusted
        }
    }
}

/// [`for_workspace`] for callers that only have the database path.
pub fn for_workspace_at(db_path: &Path, workspace_id: &str) -> CodeTrust {
    match Database::open(db_path) {
        Ok(db) => for_workspace(&db, workspace_id),
        Err(error) => {
            tracing::warn!(
                target: "claudette::code_trust",
                workspace_id,
                %error,
                "could not open the database; treating the workspace as untrusted"
            );
            CodeTrust::Untrusted
        }
    }
}

/// What a gate acts on: untrusted when the caller's stored state or the
/// marker at `path` says so.
pub fn effective(stored: CodeTrust, path: &Path) -> CodeTrust {
    if stored.is_untrusted() {
        return stored;
    }
    trust_at(path)
}

/// The state for a process spawn. The resolved env carries the database's
/// answer (the dispatcher sets [`ENV_UNTRUSTED`]), so a missing marker alone
/// can't open the gate.
pub fn for_spawn(working_dir: &Path, resolved: Option<&ResolvedEnv>) -> CodeTrust {
    let stored = if resolved.is_some_and(|env| env.vars.contains_key(ENV_UNTRUSTED)) {
        CodeTrust::Untrusted
    } else {
        CodeTrust::Trusted
    };
    effective(stored, working_dir)
}

#[cfg(test)]
pub(crate) mod tests;
