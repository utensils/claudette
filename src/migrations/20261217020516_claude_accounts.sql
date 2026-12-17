-- Extra Claude Code accounts. Each one signs in inside its own
-- CLAUDE_CONFIG_DIR (derived from the id, not stored), so its login is
-- isolated from the system login and from every other account.
CREATE TABLE IF NOT EXISTS claude_accounts (
    id         TEXT PRIMARY KEY,
    label      TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

-- Which accounts a repository's workspaces may use. No rows means only the
-- system login, which is the behavior before this table existed.
-- `is_default` marks the account new and unassigned workspaces use; at most
-- one per repository (enforced by the partial unique index).
CREATE TABLE IF NOT EXISTS repository_claude_accounts (
    repository_id TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    account_id    TEXT NOT NULL REFERENCES claude_accounts(id) ON DELETE CASCADE,
    is_default    INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (repository_id, account_id)
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_repository_claude_accounts_default
    ON repository_claude_accounts(repository_id) WHERE is_default = 1;

-- A workspace's explicit account choice. No row follows the repository
-- default; a row with NULL account_id pins the system login. Deleting the
-- account clears the choice (SET NULL would pin the system login, so the
-- row is deleted instead and the workspace falls back to the default).
CREATE TABLE IF NOT EXISTS workspace_claude_accounts (
    workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    account_id   TEXT REFERENCES claude_accounts(id) ON DELETE CASCADE
);
