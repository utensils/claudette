-- One row per assistant turn. No foreign keys on purpose: usage must outlive
-- the workspace and chat session it was recorded against.
CREATE TABLE IF NOT EXISTS turn_usage (
    message_id TEXT PRIMARY KEY,
    chat_session_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    repository_id TEXT,
    backend_id TEXT,
    backend_kind TEXT,
    harness TEXT,
    model TEXT,
    effort TEXT,
    input_tokens INTEGER,
    output_tokens INTEGER,
    cache_read_tokens INTEGER,
    cache_creation_tokens INTEGER,
    subagent_tokens INTEGER,
    cost_usd REAL,
    cost_source TEXT,
    duration_ms INTEGER,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_turn_usage_session ON turn_usage(chat_session_id);
CREATE INDEX IF NOT EXISTS idx_turn_usage_workspace ON turn_usage(workspace_id);
CREATE INDEX IF NOT EXISTS idx_turn_usage_created_at ON turn_usage(created_at);
