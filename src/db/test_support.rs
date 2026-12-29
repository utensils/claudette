//! Shared test fixtures for `db` submodule tests.
//!
//! Each domain module's `mod tests` imports from here so we don't duplicate
//! the same `make_*` helpers across files.

use crate::model::{AgentStatus, ChatMessage, ChatRole, Repository, Workspace, WorkspaceStatus};

use super::Database;

pub(crate) fn make_repo(id: &str, path: &str, name: &str) -> Repository {
    Repository {
        id: id.into(),
        path: path.into(),
        name: name.into(),
        path_slug: name.into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}

pub(crate) fn make_workspace(id: &str, repo_id: &str, name: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: repo_id.into(),
        name: name.into(),
        branch_name: format!("claudette/{name}"),
        worktree_path: None,
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: crate::model::CodeTrust::Trusted,
    }
}

pub(crate) fn setup_db_with_workspace() -> Database {
    let db = Database::open_in_memory().unwrap();
    db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
        .unwrap();
    db.insert_workspace(&make_workspace("w1", "r1", "fix-bug"))
        .unwrap();
    db
}

/// Build a `ChatMessage` anchored to the workspace's default active
/// session. Tests use `insert_workspace`, which seeds one active session,
/// so this resolves cleanly.
pub(crate) fn make_chat_msg(
    db: &Database,
    id: &str,
    ws_id: &str,
    role: ChatRole,
    content: &str,
) -> ChatMessage {
    let chat_session_id = db
        .default_session_id_for_workspace(ws_id)
        .unwrap()
        .expect("workspace must have a default session for tests");
    ChatMessage {
        id: id.into(),
        workspace_id: ws_id.into(),
        chat_session_id,
        role,
        content: content.into(),
        cost_usd: None,
        duration_ms: None,
        created_at: String::new(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
        author: None,
    }
}

/// An in-memory database with every migration applied except `id`: the
/// schema an install has when `id` is the one migration it has not run
/// yet, whatever was registered after it.
pub(crate) fn migrated_without(id: &str) -> Database {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    Database::configure_connection(&mut conn, true).unwrap();
    let db = Database { conn };
    let others: Vec<crate::migrations::Migration> = crate::migrations::MIGRATIONS
        .iter()
        .filter(|m| m.id != id)
        .map(|m| crate::migrations::Migration {
            id: m.id,
            sql: m.sql,
            legacy_version: m.legacy_version,
        })
        .collect();
    assert_eq!(
        others.len() + 1,
        crate::migrations::MIGRATIONS.len(),
        "{id} registered"
    );
    db.migrate_with(&others).unwrap();
    db
}
