-- Why a workspace sleeps, and whether it is awake only for a scheduled run.
--
-- sleep_reason: 'user' (slept by hand) or 'auto' (slept by the idle sweep).
-- Existing rows were all slept by hand, so they read 'user'. The value is
-- kept when the workspace wakes, so a workspace woken for a scheduled run
-- returns to sleep with the reason it had.
--
-- woken_for_run_at: set (RFC 3339, UTC) while a sleeping workspace is awake
-- only for a scheduled run; NULL otherwise. Persisted so the background
-- loops can skip the row on its own, and so an app restart mid-run still
-- knows to return the workspace to sleep. Any sleep, archive or restore
-- clears it.
ALTER TABLE workspaces ADD COLUMN sleep_reason TEXT NOT NULL DEFAULT 'user';
ALTER TABLE workspaces ADD COLUMN woken_for_run_at TEXT;
