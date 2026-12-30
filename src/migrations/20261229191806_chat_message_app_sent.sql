-- Whether the app sent this user message by itself: a scheduled task or
-- routine, a review note, a Monitor event, a factory brief, or a send from an
-- agent's shell. Who asked for it is not recorded, and it may have been
-- someone else over the relay, so it is never taken as the owner's word
-- (#1377, D101).
--
-- 0 for rows from before this column. Those a scheduled task sent have a
-- scheduled_task_id, which counts the same.
ALTER TABLE chat_messages ADD COLUMN app_sent INTEGER NOT NULL DEFAULT 0;
