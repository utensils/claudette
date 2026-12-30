-- Where archive left a worktree it could not remove, normally because it holds
-- uncommitted or untracked files. Restore reopens that directory, which is not
-- always <base>/<repo>/<workspace name>: a renamed workspace keeps its first
-- directory, and an imported one lives anywhere. NULL for every other row, and
-- for rows archived before this column (restore looks for theirs).
ALTER TABLE workspaces ADD COLUMN kept_worktree_path TEXT;
