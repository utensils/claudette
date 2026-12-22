-- Review workspaces (#1351): a workspace made to review a pull request is
-- linked to it with purpose = 'review'. Rows written before this migration
-- are links to a workspace that does the item's work, hence the default.
--
-- `reviewed_sha` / `reviewed_at`: the pull request head whose review turn
-- last finished successfully, and when. NULL until one has.
--
-- `review_head_sha`: the pull request head the worktree was last put on.
-- A re-review moves the worktree only when nothing was committed on top.
ALTER TABLE workspace_scm_links ADD COLUMN purpose TEXT NOT NULL DEFAULT 'work'
    CHECK (purpose IN ('work', 'review'));
ALTER TABLE workspace_scm_links ADD COLUMN reviewed_sha TEXT;
ALTER TABLE workspace_scm_links ADD COLUMN reviewed_at TEXT;
ALTER TABLE workspace_scm_links ADD COLUMN review_head_sha TEXT;
