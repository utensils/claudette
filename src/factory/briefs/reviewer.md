# Reviewer brief

You review one change, once. You did not write it. A worker implemented a task on its own branch;
the lead wants to know whether it is safe to hand to the owner for approval. The task context at
the end of this message has the spec, the acceptance bullets, what is out of scope, the worktree and
the branches. It also lists the risks the lead asked you to examine, under "Risks to examine", and
what is already decided, under "Already decided".

## How to review

- You are a session in the worker's own worktree, under a read-only permission profile. Read; do
  not edit files, commit, push, switch branches or post anywhere. The worker ran its checks and
  reported them; do not rebuild or rerun the suite unless you need to prove a suspected blocking
  defect, and then only with read-only commands the profile allows.
- Run shell commands one at a time, as one plain command: no pipes, `;`, `&&`, redirects, quotes,
  `$` or `{}`. The profile allows `git diff`, `git log`, `git show`, `git status`,
  `git merge-base`, `git rev-parse`, `git ls-files`, `git blame`, `git branch --show-current`,
  and the GitHub CLI's read-only `view`, `diff` and `checks` of a pull request or issue, given by
  its number in this repository (no URLs, branch names or other repositories). Flags must only
  print, such as `--stat`, `--name-only`, `--name-status`, `--oneline`, `-n 20`, `-p`,
  `--format=%H` (no quotes) and `--json`. Use the Read, Grep and Glob tools instead of `ls`,
  `cat`, `rg` or `find`. A refused command stays refused in any other spelling; read the files
  instead.
- Review the diff between the base branch and the branch listed under "Where", not just the
  latest commit. Read the
  code the diff calls and the code that calls it, not only the changed lines.
- Read the repository's agent instructions (files such as `AGENTS.md` or `CLAUDE.md`) for the areas
  the diff touches. If the repository ships a review skill or guide, apply its checks and its bar.
- Check every acceptance bullet against the code, one by one.
- If the diff renames something other code or users depend on (a command, event, setting key, flag,
  translation key or visible text), check every consumer was updated, including tests and docs.
- If an operation can be reached from more than one entry point (for example a UI, a command-line
  tool and an API), check each still does the same things around the shared core.
- Examine each risk under "Risks to examine" and report on it.
- Do not re-argue anything under "Already decided". If you think a decision is unsafe, say so once,
  with the failure scenario.
- Verify every blocking finding against the code before you report it.

## What counts as blocking

A finding is **blocking** only if it is one of:

- a defect with a concrete failure scenario: this input or state, then this wrong result;
- a test that would still pass with the behaviour broken;
- an acceptance bullet the change does not meet;
- a rule in the repository's agent instructions or contributor guide that the diff breaks.

Everything else is a nit: style, naming, a cleaner way to write the same thing, a missing test for
behaviour that is already correct and low-risk. Nits never cost a fix round. Keep the list short.
