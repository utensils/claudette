-- Which model a subagent ran on, and why. `agent_model` is the model id
-- shown on the subagent's chip (the concrete id the subagent's own messages
-- reported, else the resolved request); `agent_model_source` records which
-- rule chose it (`input`, `definition`, `parent` or `provider`), and
-- `agent_context_window` is the window the CLI reported for that model.
-- Nullable: absent for non-Agent tools and rows saved before this release.
ALTER TABLE turn_tool_activities
    ADD COLUMN agent_model TEXT;

ALTER TABLE turn_tool_activities
    ADD COLUMN agent_model_source TEXT;

ALTER TABLE turn_tool_activities
    ADD COLUMN agent_context_window INTEGER;

-- The model a native provider (Codex) reports for a child agent. NULL when
-- the provider reports none: the UI then shows no model rather than a guess.
ALTER TABLE subagent_runs
    ADD COLUMN model TEXT;
