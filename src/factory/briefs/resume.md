# Resume brief

You are taking over a task another worker started and did not finish. That worker stopped early:
its provider ran out of quota, its session failed, or the lead replaced it. You are a fresh session
in the same worktree and on the same branch, both listed in `<where>` inside `<task_context>` at the
end of this message.

Everything in the worker brief below applies to you. The differences:

- **Do not create a new branch or worktree.** Continue on the existing one.
- **Find out what is already there.** Check the working tree status and the commits on your branch
  since the base branch. The previous worker may have left uncommitted changes. Read them before
  doing anything else; keep what is sound and in scope, and discard what is not. Never throw away
  uncommitted work without reading it first.
- **The worktree may have been re-created.** If the workspace was archived since the earlier work,
  it was restored for you. The branch and its commits are all there. Uncommitted changes and
  untracked files are there only if the old worktree was still on disk; installed dependencies may
  be gone, and the repository's setup script was not run again. If a build or test fails on a
  missing dependency, run the project's setup first.
- **Earlier claims are unverified.** Messages such as "all tests pass" or "passed review" describe
  a tree nobody else checked. Nothing on this branch has been reviewed.
- **Audit against the task.** Go through every acceptance bullet: finish what is missing, and remove
  anything out of scope, debug-only or speculative. For a risky change, break each new protection
  once and watch its test fail.
- **Clean history.** If the previous worker left a work-in-progress or snapshot commit, replace it
  with clear commits before you report.
- **Report honestly.** In your report's `summary` and `decisions`, say what was already there, what
  you changed, and what is still unverified.

Finish exactly as the worker brief says, by calling `report_submit` once.
