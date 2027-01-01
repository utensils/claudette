-- Agent work a remote person started (issue #1487), so that removing them
-- stops it after their session's grace period, or after a restart, too.
--
-- One row per piece of work and starter: `work` is `chat`, `run` (a factory
-- run) or `routine` (a routine or wake-up). A chat can have several, one per
-- person who prompted it. Work without a row is the machine owner's: their
-- own prompt or resume deletes the rows.
--
-- `kind` and the identity columns are those of `factory_starters`, with ''
-- for "none" so that they can be part of the key. Neither `work` nor `kind`
-- has a CHECK, so a later release can add values. `host` names the program
-- the work runs in (`app` or `server`): the two can share this database, and
-- only the one that runs an agent can stop it. `confirmed` is 0 while the
-- start is still being carried out. `stop_requested_at` is set by a removal
-- and stays until the work was stopped, so a stop that fails is tried again.
CREATE TABLE IF NOT EXISTS remote_work (
    work                TEXT NOT NULL,
    work_id             TEXT NOT NULL,
    host                TEXT NOT NULL,
    kind                TEXT NOT NULL,
    relay_origin        TEXT NOT NULL DEFAULT '',
    account_id          TEXT NOT NULL DEFAULT '',
    account_fingerprint TEXT NOT NULL DEFAULT '',
    device_id           TEXT NOT NULL DEFAULT '',
    confirmed           INTEGER NOT NULL DEFAULT 1,
    started_at          TEXT NOT NULL,
    stop_requested_at   TEXT,
    PRIMARY KEY (work, work_id, host, kind, relay_origin, account_id,
                 account_fingerprint, device_id)
);
CREATE INDEX IF NOT EXISTS idx_remote_work_account
    ON remote_work (relay_origin, account_id);
CREATE INDEX IF NOT EXISTS idx_remote_work_stop_requested
    ON remote_work (host) WHERE stop_requested_at IS NOT NULL;

CREATE TRIGGER IF NOT EXISTS remote_work_follows_chat
    AFTER DELETE ON chat_sessions
    BEGIN
        DELETE FROM remote_work WHERE work = 'chat' AND work_id = OLD.id;
    END;
CREATE TRIGGER IF NOT EXISTS remote_work_follows_run
    AFTER DELETE ON factory_runs
    BEGIN
        DELETE FROM remote_work WHERE work = 'run' AND work_id = OLD.id;
    END;
CREATE TRIGGER IF NOT EXISTS remote_work_follows_routine
    AFTER DELETE ON agent_scheduled_tasks
    BEGIN
        DELETE FROM remote_work WHERE work = 'routine' AND work_id = OLD.id;
    END;

-- A directly paired device's access is in `server.toml`, not here. These are
-- the sessions each config file was last seen to hold (`session_id` is the
-- stable id, never the token), and when one was no longer in it.
CREATE TABLE IF NOT EXISTS paired_sessions (
    session_id TEXT PRIMARY KEY,
    config     TEXT NOT NULL,
    ended_at   TEXT
);

-- Identities of an account that the machine's owner replaced after comparing
-- the new one. A grant still names the identity it was given to, so without
-- this the old one would look as if it had access.
CREATE TABLE IF NOT EXISTS relay_replaced_identities (
    relay_origin        TEXT NOT NULL,
    account_id          TEXT NOT NULL,
    account_fingerprint TEXT NOT NULL,
    replaced_at         TEXT NOT NULL,
    PRIMARY KEY (relay_origin, account_id, account_fingerprint)
);

-- A version that does not know who resumes leaves the previous starter in
-- place, and removing that person would then stop the work of somebody else.
-- So a resume forgets the starter, and this version writes it afterwards.
CREATE TRIGGER IF NOT EXISTS factory_resume_forgets_starter
    AFTER UPDATE OF status ON factories
    WHEN NEW.status = 'active' AND OLD.status <> 'active'
    BEGIN
        DELETE FROM factory_starters WHERE factory_id = NEW.id;
    END;
CREATE TRIGGER IF NOT EXISTS routine_resume_forgets_starter
    AFTER UPDATE OF enabled ON agent_scheduled_tasks
    WHEN NEW.enabled = 1 AND OLD.enabled = 0 AND OLD.disabled_reason IS NOT NULL
    BEGIN
        DELETE FROM remote_work WHERE work = 'routine' AND work_id = NEW.id;
    END;
