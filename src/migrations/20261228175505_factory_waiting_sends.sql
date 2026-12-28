-- Prompts for factory runs that met a bot editing files in the workspace, in
-- the order to send them. Rules live in src/factory/waiting_sends.rs.
CREATE TABLE IF NOT EXISTS factory_waiting_sends (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES factory_runs(id) ON DELETE CASCADE,
    chat_session_id TEXT NOT NULL,
    prompt TEXT NOT NULL,
    -- How to send it (`agent_host::SendSpec`).
    spec_json TEXT NOT NULL,
    -- For the first prompt of a reviewer: what its fallback agent needs
    -- (`waiting_sends::Standby`).
    standby_json TEXT,
    -- Set while it is being sent. A row that has this when the app starts may
    -- or may not have been sent, so it is never sent again.
    claimed_at TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_factory_waiting_sends_run ON factory_waiting_sends(run_id);
