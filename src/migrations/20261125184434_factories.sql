CREATE TABLE IF NOT EXISTS factories (
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    lead_workspace_id TEXT NOT NULL UNIQUE REFERENCES workspaces(id) ON DELETE CASCADE,
    lead_session_id TEXT,
    name TEXT NOT NULL,
    goal TEXT NOT NULL DEFAULT '',
    recipe_json TEXT NOT NULL,
    permissions_json TEXT NOT NULL DEFAULT '{}',
    max_workers INTEGER NOT NULL DEFAULT 3,
    budget_usd REAL,
    status TEXT NOT NULL DEFAULT 'active',
    next_decision_seq INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS factory_tasks (
    id TEXT PRIMARY KEY,
    factory_id TEXT NOT NULL REFERENCES factories(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    spec TEXT NOT NULL DEFAULT '',
    acceptance_json TEXT NOT NULL DEFAULT '[]',
    out_of_scope TEXT NOT NULL DEFAULT '',
    stage TEXT NOT NULL DEFAULT 'backlog',
    blocked_reason TEXT,
    risk TEXT NOT NULL DEFAULT 'routine',
    depends_on_json TEXT NOT NULL DEFAULT '[]',
    hot_files_json TEXT NOT NULL DEFAULT '[]',
    workspace_id TEXT REFERENCES workspaces(id) ON DELETE SET NULL,
    issue_number INTEGER,
    issue_url TEXT,
    pr_number INTEGER,
    pr_url TEXT,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_factory_tasks_factory ON factory_tasks(factory_id);
CREATE INDEX IF NOT EXISTS idx_factory_tasks_workspace ON factory_tasks(workspace_id);

-- Session and workspace ids are plain TEXT with no foreign key: a run's record
-- must outlive the worker's workspace and chat session.
CREATE TABLE IF NOT EXISTS factory_runs (
    id TEXT PRIMARY KEY,
    factory_id TEXT NOT NULL REFERENCES factories(id) ON DELETE CASCADE,
    task_id TEXT REFERENCES factory_tasks(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    role_kind TEXT NOT NULL,
    parent_run_id TEXT,
    workspace_id TEXT,
    chat_session_id TEXT,
    backend_id TEXT,
    model TEXT,
    effort TEXT,
    permission TEXT,
    status TEXT NOT NULL DEFAULT 'queued',
    choice_reason TEXT,
    deadline_at TEXT,
    report_json TEXT,
    error TEXT,
    started_at TEXT,
    finished_at TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_factory_runs_factory ON factory_runs(factory_id);
CREATE INDEX IF NOT EXISTS idx_factory_runs_task ON factory_runs(task_id);
CREATE INDEX IF NOT EXISTS idx_factory_runs_session ON factory_runs(chat_session_id);
CREATE INDEX IF NOT EXISTS idx_factory_runs_status ON factory_runs(status);

CREATE TABLE IF NOT EXISTS factory_leases (
    kind TEXT NOT NULL,
    resource TEXT NOT NULL,
    factory_id TEXT NOT NULL,
    run_id TEXT NOT NULL REFERENCES factory_runs(id) ON DELETE CASCADE,
    acquired_at TEXT NOT NULL,
    PRIMARY KEY (kind, resource)
);
CREATE INDEX IF NOT EXISTS idx_factory_leases_run ON factory_leases(run_id);

-- Append-only.
CREATE TABLE IF NOT EXISTS factory_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    factory_id TEXT NOT NULL REFERENCES factories(id) ON DELETE CASCADE,
    task_id TEXT,
    run_id TEXT,
    kind TEXT NOT NULL,
    seq INTEGER,
    body TEXT NOT NULL DEFAULT '',
    data_json TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_factory_events_factory ON factory_events(factory_id, id);
