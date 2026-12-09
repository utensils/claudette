-- Why an agent session ended: completed, error, stopped, rolled_back,
-- interrupted or limit (see `claudette::model::EndReason`). Written by the
-- first `end_agent_session` call and cleared by `reopen_agent_session`.
-- Nullable with no default: open sessions and rows ended before this
-- release stay NULL. "No reply" is never stored; it is derived at query time.
ALTER TABLE agent_sessions
    ADD COLUMN end_reason TEXT;
