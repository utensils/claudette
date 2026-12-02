-- Durable runs a launcher (`claudette agent run`) registers from inside a
-- chat's agent process. Attributed by a per-session in-memory credential;
-- observer_id is the app run that owns the credential, so rows left
-- `running` by an earlier app run can be marked `lost`.
CREATE TABLE IF NOT EXISTS child_runs (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    observer_id TEXT NOT NULL,
    name TEXT,
    command TEXT NOT NULL,
    harness TEXT,
    pid INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'running',
    exit_code INTEGER,
    summary TEXT,
    log_path TEXT NOT NULL,
    started_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    finished_at TEXT,
    stop_requested INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_child_runs_session ON child_runs(session_id);
