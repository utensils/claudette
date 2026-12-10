-- Who did what in a chat (issue #1127, relay phase 2): the author of each
-- prompt, steer, answer and approval that came from another device.
--
-- Only actions from paired devices and relayed sessions get a row. Every
-- action without one, including everything written before this table
-- existed, was the local user's.
--
-- Prompts and steers are keyed by the chat message they created; answers
-- and approvals by the tool call they resolved, since neither is a chat
-- message. For a relay author, `account_fingerprint` is the verified
-- identity (the pinned device log), `device_name` comes from that log, and
-- `display_name` is what the relay supplied: shown, but never trusted.
--
-- `action` and `author_kind` have no CHECK: the Rust side
-- (`db::attribution`) validates them, so a later release can add kinds
-- without rebuilding the table. Author kinds: `paired_device`, `relay`,
-- and, reserved for factory and agent attribution, `agent` (`session_id`
-- is the sending chat session) and `factory` (`session_id` is the factory
-- run). A reader that does not know a kind shows "another device".
-- `device_name` is NULL for authors that are not devices.
CREATE TABLE IF NOT EXISTS chat_attributions (
    id                  INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_session_id     TEXT    NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    action              TEXT    NOT NULL,
    message_id          TEXT,
    tool_use_id         TEXT,
    author_kind         TEXT    NOT NULL,
    session_id          TEXT,
    device_name         TEXT,
    account_id          TEXT,
    account_fingerprint TEXT,
    device_id           TEXT,
    display_name        TEXT,
    own_account         INTEGER NOT NULL DEFAULT 0,
    created_at          TEXT    NOT NULL DEFAULT (datetime('now')),
    CHECK ((message_id IS NULL) <> (tool_use_id IS NULL))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_chat_attributions_message
    ON chat_attributions (message_id) WHERE message_id IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS idx_chat_attributions_tool_use
    ON chat_attributions (chat_session_id, tool_use_id, action) WHERE tool_use_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_chat_attributions_chat
    ON chat_attributions (chat_session_id);
