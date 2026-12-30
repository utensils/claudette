-- Mark what forks copied before they kept its authors (#1461). Such a copy
-- has no author, though someone else or the app may have written the original,
-- and the original may be gone. So it is not taken as the owner's word: marked
-- as the app's own sends are.
--
-- Nothing records that a workspace is a fork. A fork gets its messages within
-- moments of its creation, all of them before its first checkpoint; no agent
-- answers, or finishes a turn, that soon in a new workspace. All these times
-- are the database's.
UPDATE chat_messages SET app_sent = 1
 WHERE workspace_id IN (
        SELECT w.id FROM workspaces w
         WHERE EXISTS (SELECT 1 FROM conversation_checkpoints c
                        WHERE c.workspace_id = w.id
                          AND c.created_at <= datetime(w.created_at, '+2 seconds'))
            OR EXISTS (SELECT 1 FROM chat_messages m
                        WHERE m.workspace_id = w.id AND m.role = 'assistant'
                          AND m.created_at <= datetime(w.created_at, '+2 seconds')))
   AND created_at <= COALESCE(
        (SELECT MIN(c.created_at) FROM conversation_checkpoints c
          WHERE c.workspace_id = chat_messages.workspace_id),
        (SELECT datetime(w.created_at, '+2 seconds') FROM workspaces w
          WHERE w.id = chat_messages.workspace_id));
