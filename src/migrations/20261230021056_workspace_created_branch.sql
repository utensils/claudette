-- The branch Claudette created for a workspace. NULL when it created none (an
-- imported worktree). Deleting a workspace deletes only this branch, never one
-- that was merely checked out in its worktree.
ALTER TABLE workspaces ADD COLUMN created_branch TEXT;

-- Claudette names a branch '<prefix>/<workspace name>', or just the name, and
-- puts its worktree in '<base>/<path_slug>/'. An imported worktree can match the
-- name but rarely the directory. Leave everything else unclaimed: keeping one
-- branch too many loses nothing. Archived rows have no path left to check.
UPDATE workspaces SET created_branch = branch_name
WHERE (branch_name = name
       OR substr(branch_name, -(length(name) + 1)) = '/' || name)
  AND (worktree_path IS NULL OR EXISTS (
        SELECT 1 FROM repositories r
        WHERE r.id = workspaces.repository_id
          -- rtrim() strips the last path segment, leaving '.../<path_slug>/'.
          AND substr(rtrim(replace(worktree_path, '\', '/'),
                           replace(replace(worktree_path, '\', '/'), '/', '')),
                     -(length(r.path_slug) + 2)) = '/' || r.path_slug || '/'));
