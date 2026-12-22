-- Durable state of workflow runs. Rules live in src/workflow/store.rs.
--
-- Statuses and kinds have no CHECK, so a later version can add one without a
-- migration. For the same reason "over" is never a list of statuses: a run is
-- over once `ended_at` is set, an agent once `finished_at` is, and an action is
-- open while it is `pending` or `claimed`.
CREATE TABLE IF NOT EXISTS workflow_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    origin_kind TEXT NOT NULL,
    -- For the origin `chat_session`. NULL once that chat is deleted.
    origin_session_id TEXT REFERENCES chat_sessions(id) ON DELETE SET NULL,
    -- The chat message that started the run. Not a foreign key: the run
    -- outlives a message that is rolled back.
    origin_message_id TEXT,
    -- Reserved: the schedule, task or factory another kind of origin names.
    origin_ref TEXT,
    message TEXT,
    quote TEXT,
    -- Copies made when the run was created, and never updated.
    definition_json TEXT NOT NULL,
    bots_json TEXT NOT NULL,
    -- `state_json` is the only truth about where the run is. `status` is
    -- written from it, for lists.
    state_version INTEGER NOT NULL,
    state_json TEXT NOT NULL,
    status TEXT NOT NULL,
    -- What the run waits for before it can go on, such as the workspace.
    waiting_for TEXT,
    -- Why the run ended, when the workflow itself did not end it.
    end_reason TEXT,
    error TEXT,
    extra_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    ended_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_workflow_runs_workspace ON workflow_runs(workspace_id);
CREATE INDEX IF NOT EXISTS idx_workflow_runs_origin_session ON workflow_runs(origin_session_id);
CREATE INDEX IF NOT EXISTS idx_workflow_runs_active ON workflow_runs(created_at) WHERE ended_at IS NULL;

-- One row per try of one agent. `action_id` is the action that runs it.
CREATE TABLE IF NOT EXISTS workflow_run_agents (
    run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
    action_id TEXT NOT NULL,
    step TEXT NOT NULL,
    -- The engine's count of steps begun when this agent was asked for.
    visit INTEGER NOT NULL,
    -- 1 the first time this step's agents ran in the run, then 2, and so on.
    round INTEGER NOT NULL,
    -- 1 for the first try, so `attempt - 1` is the number of retries.
    attempt INTEGER NOT NULL,
    bot TEXT NOT NULL,
    bot_json TEXT NOT NULL,
    chat_session_id TEXT REFERENCES chat_sessions(id) ON DELETE SET NULL,
    -- The commit it was asked about, and the one it finished on.
    commit_sha TEXT,
    result_commit_sha TEXT,
    status TEXT NOT NULL,
    deadline TEXT,
    outcome TEXT,
    report_json TEXT,
    error TEXT,
    extra_json TEXT,
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    PRIMARY KEY (run_id, action_id)
);
CREATE INDEX IF NOT EXISTS idx_workflow_run_agents_session ON workflow_run_agents(chat_session_id);

-- Every event that changed a run, in order. Rows are only ever added.
CREATE TABLE IF NOT EXISTS workflow_events (
    run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    event_json TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (run_id, seq)
);

CREATE TABLE IF NOT EXISTS workflow_actions (
    -- The order to carry actions out in.
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES workflow_runs(id) ON DELETE CASCADE,
    -- Unique only within its run.
    action_id TEXT NOT NULL,
    -- The event that asked for it. NULL when the run ended without one.
    event_seq INTEGER,
    step TEXT NOT NULL,
    kind TEXT NOT NULL,
    action_json TEXT NOT NULL,
    status TEXT NOT NULL,
    claimed_by TEXT,
    claimed_at TEXT,
    settled_at TEXT,
    -- What came back that the engine does not need. For a choice of agents:
    -- its reason, the plugin and the plugin's version.
    result_json TEXT,
    extra_json TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (run_id, action_id)
);
CREATE INDEX IF NOT EXISTS idx_workflow_actions_open ON workflow_actions(status, claimed_by)
    WHERE status IN ('pending', 'claimed');

-- However a run ends, nothing of it stays open. The engine closes its own
-- actions first, so this has work to do only when something else ended the run.
-- Whatever somebody had already started still has to be stopped: that becomes a
-- `cancel` action, shaped as the engine's own.
CREATE TRIGGER IF NOT EXISTS workflow_run_ended
AFTER UPDATE OF ended_at ON workflow_runs
WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
BEGIN
    INSERT INTO workflow_actions (run_id, action_id, step, kind, action_json, status, created_at)
        SELECT run_id, 'cancel/' || action_id, step, 'cancel',
               json_object('id', 'cancel/' || action_id, 'step', step, 'commit', NULL,
                           'type', 'cancel', 'target', action_id),
               'pending', NEW.ended_at
        FROM workflow_actions
        WHERE run_id = NEW.id AND status = 'claimed' AND kind <> 'cancel'
        ORDER BY seq;
    UPDATE workflow_actions SET status = 'cancelled', settled_at = NEW.ended_at
        WHERE run_id = NEW.id AND status IN ('pending', 'claimed') AND kind <> 'cancel';
    UPDATE workflow_run_agents SET status = 'cancelled', finished_at = NEW.ended_at
        WHERE run_id = NEW.id AND finished_at IS NULL;
    UPDATE workflow_runs SET waiting_for = NULL
        WHERE id = NEW.id AND waiting_for IS NOT NULL;
END;

-- The three zeros give these times the width Rust writes, so they sort together.
--
-- The chat a run answers to was deleted: nobody is left to see it or to answer
-- its questions, so it stops. It keeps its history, detached.
CREATE TRIGGER IF NOT EXISTS workflow_run_origin_session_deleted
AFTER UPDATE OF origin_session_id ON workflow_runs
WHEN OLD.origin_session_id IS NOT NULL AND NEW.origin_session_id IS NULL
    AND NEW.ended_at IS NULL
BEGIN
    UPDATE workflow_runs
        SET status = 'stopped', end_reason = 'session_deleted',
            ended_at = strftime('%Y-%m-%dT%H:%M:%f000Z', 'now'),
            updated_at = strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')
        WHERE id = NEW.id;
END;

-- The chat of an agent still at work was deleted: its result can never arrive,
-- so the run would wait forever. A finished agent only loses the link.
CREATE TRIGGER IF NOT EXISTS workflow_agent_session_deleted
AFTER UPDATE OF chat_session_id ON workflow_run_agents
WHEN OLD.chat_session_id IS NOT NULL AND NEW.chat_session_id IS NULL
    AND NEW.finished_at IS NULL
BEGIN
    UPDATE workflow_runs
        SET status = 'stopped', end_reason = 'agent_session_deleted',
            ended_at = strftime('%Y-%m-%dT%H:%M:%f000Z', 'now'),
            updated_at = strftime('%Y-%m-%dT%H:%M:%f000Z', 'now')
        WHERE id = NEW.run_id AND ended_at IS NULL;
END;
