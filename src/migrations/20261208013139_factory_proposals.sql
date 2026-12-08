-- Starting a factory (T25).
--
-- factory_proposals: a factory an agent proposed in an ordinary chat
-- (`propose_factory`). Only the owner turns one into a factory: accepting
-- is `create_factory` with `proposal_id`, which moves `open` to `accepted`
-- once and links the factory. `refuses` is set when the owner dismisses a
-- proposal ("Keep working here"): the chat then refuses further proposals
-- until the owner clears it (an owner-invoked `/factory` in that chat).
CREATE TABLE IF NOT EXISTS factory_proposals (
    id TEXT PRIMARY KEY,
    chat_session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    workspace_id TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    factory_id TEXT REFERENCES factories(id) ON DELETE SET NULL,
    refuses INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    resolved_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_factory_proposals_session
    ON factory_proposals(chat_session_id, created_at);

-- factory_drafts: a factory saved as a draft ("Save as draft"), created
-- paused with no lead brief sent. Written before the factory row (so no
-- foreign key); `started_at` is claimed once by the first resume, which
-- sends the brief. A factory without a row here was never a draft.
CREATE TABLE IF NOT EXISTS factory_drafts (
    factory_id TEXT PRIMARY KEY,
    source_chat_session_id TEXT,
    created_at TEXT NOT NULL,
    started_at TEXT
);
CREATE TRIGGER IF NOT EXISTS factory_drafts_follow_factory
    AFTER DELETE ON factories
    BEGIN
        DELETE FROM factory_drafts WHERE factory_id = OLD.id;
    END;
