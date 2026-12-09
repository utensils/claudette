-- Support scheduled tasks that create a FRESH workspace (git worktree + default
-- chat session) in a target repository at fire time, instead of requiring an
-- existing workspace.
--
-- Changes:
--   1. `agent_scheduled_tasks.workspace_id` becomes NULLABLE (NULL when
--      `create_new_workspace = 1`).
--   2. New `agent_scheduled_tasks.repository_id` (NOT NULL, references
--      `repositories(id) ON DELETE CASCADE`), backfilled from `workspaces` for
--      all existing rows.
--   3. New `agent_scheduled_tasks.create_new_workspace` flag (0 = target
--      existing `workspace_id`, legacy behavior; 1 = create a fresh workspace
--      in `repository_id` on each fire).
--   4. New `agent_scheduled_task_runs.workspace_id` column (nullable, no FK so
--      run history survives workspace archival/deletion) recording which
--      workspace each fire landed in.
--
-- `agent_scheduled_task_runs` holds a foreign key referencing
-- `agent_scheduled_tasks(id) ON DELETE CASCADE`, and migrations run inside a
-- transaction with `PRAGMA foreign_keys = ON`. Staging runs into a scratch
-- table and dropping `agent_scheduled_task_runs` before rebuilding
-- `agent_scheduled_tasks` avoids cascading deletes or FK errors while keeping
-- every existing run record intact and backfilling its `workspace_id`.

CREATE TABLE _migrating_scheduled_task_runs AS
SELECT
    r.id,
    r.task_id,
    t.workspace_id,
    r.chat_session_id,
    r.source,
    r.fired_at,
    r.error
FROM agent_scheduled_task_runs r
LEFT JOIN agent_scheduled_tasks t ON t.id = r.task_id;

DROP TABLE agent_scheduled_task_runs;

CREATE TABLE agent_scheduled_tasks_new (
    id                   TEXT PRIMARY KEY,
    chat_session_id      TEXT REFERENCES chat_sessions(id) ON DELETE CASCADE,
    workspace_id         TEXT REFERENCES workspaces(id) ON DELETE CASCADE,
    repository_id        TEXT NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    create_new_session   INTEGER NOT NULL DEFAULT 0,
    create_new_workspace INTEGER NOT NULL DEFAULT 0,
    kind                 TEXT NOT NULL CHECK (kind IN ('wakeup', 'cron')),
    name                 TEXT,
    prompt               TEXT NOT NULL,
    reason               TEXT,
    fire_at              TEXT,
    cron_expr            TEXT,
    recurring            INTEGER NOT NULL DEFAULT 0,
    enabled              INTEGER NOT NULL DEFAULT 1,
    created_at           TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at           TEXT NOT NULL DEFAULT (datetime('now')),
    last_fired_at        TEXT,
    next_fire_at         TEXT,
    backend_id           TEXT,
    model                TEXT,
    failure_count        INTEGER NOT NULL DEFAULT 0,
    last_failed_at       TEXT,
    last_error           TEXT,
    disabled_reason      TEXT
);

INSERT INTO agent_scheduled_tasks_new (
    id, chat_session_id, workspace_id, repository_id, create_new_session, create_new_workspace,
    kind, name, prompt, reason, fire_at, cron_expr, recurring, enabled, created_at, updated_at,
    last_fired_at, next_fire_at, backend_id, model, failure_count, last_failed_at, last_error,
    disabled_reason
)
SELECT
    t.id, t.chat_session_id, t.workspace_id, w.repository_id, t.create_new_session, 0,
    t.kind, t.name, t.prompt, t.reason, t.fire_at, t.cron_expr, t.recurring, t.enabled,
    t.created_at, t.updated_at, t.last_fired_at, t.next_fire_at, t.backend_id, t.model,
    t.failure_count, t.last_failed_at, t.last_error, t.disabled_reason
FROM agent_scheduled_tasks t
JOIN workspaces w ON w.id = t.workspace_id;

DROP TABLE agent_scheduled_tasks;

ALTER TABLE agent_scheduled_tasks_new RENAME TO agent_scheduled_tasks;

CREATE INDEX idx_agent_scheduled_tasks_next_fire
    ON agent_scheduled_tasks(enabled, next_fire_at);

CREATE INDEX idx_agent_scheduled_tasks_session
    ON agent_scheduled_tasks(chat_session_id, kind);

CREATE INDEX idx_agent_scheduled_tasks_repo
    ON agent_scheduled_tasks(repository_id);

CREATE UNIQUE INDEX idx_agent_scheduled_tasks_name
    ON agent_scheduled_tasks(name)
    WHERE name IS NOT NULL;

CREATE TABLE agent_scheduled_task_runs (
    id              TEXT PRIMARY KEY,
    task_id         TEXT NOT NULL REFERENCES agent_scheduled_tasks(id) ON DELETE CASCADE,
    workspace_id    TEXT,
    chat_session_id TEXT,
    source          TEXT NOT NULL,
    fired_at        TEXT NOT NULL,
    error           TEXT
);

INSERT INTO agent_scheduled_task_runs (
    id, task_id, workspace_id, chat_session_id, source, fired_at, error
)
SELECT
    id, task_id, workspace_id, chat_session_id, source, fired_at, error
FROM _migrating_scheduled_task_runs;

DROP TABLE _migrating_scheduled_task_runs;

CREATE INDEX idx_agent_scheduled_task_runs_task
    ON agent_scheduled_task_runs(task_id, fired_at);

CREATE INDEX idx_agent_scheduled_task_runs_fired
    ON agent_scheduled_task_runs(fired_at);
