-- The subagent-token sums of `turn_usage` look checkpoints up by their
-- anchor message at every turn end and every tool-activity save; without
-- this they scan `conversation_checkpoints`.
CREATE INDEX IF NOT EXISTS idx_conversation_checkpoints_message
    ON conversation_checkpoints(message_id);

-- The D31 reviewer cap (`factory_session_had_review_run`) runs on every
-- send: it asks whether the session is a tab a reviewer abandoned for its
-- fallback. Partial, so it holds only those `fallback_used` notes; the
-- query repeats the predicate so the planner can use it. `json_valid` comes
-- first so a note whose data is not JSON is left out instead of failing its
-- INSERT.
CREATE INDEX IF NOT EXISTS idx_factory_events_abandoned_session
    ON factory_events(json_extract(data_json, '$.abandoned_session'))
    WHERE kind = 'note'
      AND json_valid(data_json)
      AND json_extract(data_json, '$.event') = 'fallback_used';
