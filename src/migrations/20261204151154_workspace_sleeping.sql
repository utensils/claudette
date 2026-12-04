-- A sleeping workspace keeps its worktree, branch and chat history but runs
-- nothing in the background: no agent process, no terminals, no SCM / CI
-- polling, no branch reconcile and no scheduled-task fires. The flag is
-- user-set from the sidebar context menu and cleared when the workspace is
-- opened again, so it must survive an app restart.
ALTER TABLE workspaces ADD COLUMN sleeping INTEGER NOT NULL DEFAULT 0;
