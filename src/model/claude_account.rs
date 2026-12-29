use serde::{Deserialize, Serialize};

/// An extra Claude Code account the user signed in to from Claudette.
///
/// The system login (whatever `claude` uses with no `CLAUDE_CONFIG_DIR`
/// override) is not a row: it is the implicit account every workspace uses
/// when nothing else is chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaudeAccount {
    pub id: String,
    pub label: String,
    pub sort_order: i32,
    pub created_at: String,
}

/// The accounts one repository's workspaces may use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RepositoryClaudeAccounts {
    /// Accounts enabled for the repository, besides the system login.
    pub account_ids: Vec<String>,
    /// The account new workspaces use. `None` is the system login.
    pub default_account_id: Option<String>,
}

/// A workspace's explicit account choice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "account_id", rename_all = "snake_case")]
pub enum WorkspaceClaudeAccountChoice {
    /// Follow the repository default (no row stored).
    Inherit,
    /// Pin the system login.
    SystemLogin,
    /// Pin one account.
    Account(String),
}
