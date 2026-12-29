-- Whether code from the workspace's own files may run: 'trusted' or
-- 'untrusted'. Set to 'untrusted' for a workspace made from a fork PR.
ALTER TABLE workspaces ADD COLUMN code_trust TEXT NOT NULL DEFAULT 'trusted';
