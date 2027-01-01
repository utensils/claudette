-- A Claude resume is a background attempt with its own SendMessage ID.
-- Keep the original launch link for checkpoint and teammate joins.
ALTER TABLE subagent_runs ADD COLUMN resume_tool_use_id TEXT;
