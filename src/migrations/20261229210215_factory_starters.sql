-- Who created or last resumed a factory (issue #1210, D102): a factory
-- pauses when that person is removed from this machine.
--
-- One row per factory, replaced by each create and resume in the same
-- transaction as the move to `active`. A factory without a row (created
-- before this table) has no known starter and is never paused for one.
--
-- `kind` has no CHECK, so a later release can add kinds: `local` (the
-- app's window or CLI), `paired_device` (`device_id` is the paired
-- session's stable id, never its token), `own_device` (a relay device of
-- the host's own account) and `person` (another relay account, named as
-- `relay_person_grants` names it, with the fingerprint it had). Only a
-- `person` can lose access in a way that pauses the factory.
CREATE TABLE IF NOT EXISTS factory_starters (
    factory_id          TEXT PRIMARY KEY REFERENCES factories(id) ON DELETE CASCADE,
    kind                TEXT NOT NULL,
    relay_origin        TEXT,
    account_id          TEXT,
    account_fingerprint TEXT,
    device_id           TEXT,
    started_at          TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_factory_starters_account
    ON factory_starters (relay_origin, account_id);
