---
name: pull-request
description: "Open a pull request for the current branch against main, following this repo's PR template and conventional-commit title rules."
when_to_use: "Use when the user types /pull-request or asks you to open, create or submit a PR for the current branch."
argument-hint: "[draft]"
---

Open a pull request for the current branch against `main`.

## Arguments

- `$ARGUMENTS` — Pass `draft` to create a draft PR (e.g., `/pull-request draft`). If omitted, creates a regular PR.

## Steps

1. **Pre-flight checks** — Run what applies to what changed (see "Before you commit" in `AGENTS.md`). `make check` runs everything CI checks on a PR except the platform jobs; if `src-tauri/` changed, also run `make check-tauri`, which CI does not run. Fix any failure before proceeding; never delete tests or weaken assertions to get green. If only docs or agent instructions changed, say in the PR that no code checks applied.

2. **Rebase on origin/main** — Ensure the branch is up to date:
   - Run `git fetch origin main` and `git rebase origin/main`
   - Resolve conflicts one file at a time, preserving the intent of both sides; stop and ask if a resolution is ambiguous
   - After a rebase that pulled in new commits, re-run the pre-flight checks

3. **Analyze changes** — Review every commit on the branch:
   - `git log origin/main..HEAD --oneline`
   - `git diff origin/main...HEAD`

4. **Find the linked issue** — `.github/PULL_REQUEST_TEMPLATE.md` requires a maintainer-approved issue. Look for one in the branch name, commit footers and the conversation, or with `gh issue list --search`. If there is none, say so plainly in the Linked Issue section; never invent an issue number.

5. **Draft the PR** — Follow the template's sections, in order:
   - **Title:** conventional commit format, `<type>(<scope>): <description>`, at most 100 characters (the `PR title` check enforces it, and with a squash merge it becomes the commit). Pick the type by who notices the change: `feat` / `fix` / `perf` only for user-visible behavior.
   - **Linked Issue:** `Closes #N`
   - **Summary:** what changed and why, in a few bullets. Call out any intentional behavior change (see "Regression discipline" in `AGENTS.md`) and anything a reviewer should look at closely. A mermaid diagram helps for schema changes, new flows or architectural changes.
   - **Screenshots:** before/after for UI changes, otherwise "N/A"
   - **UAT Plan:** concrete checklist steps a reviewer can follow, with the exact commands, UI path and expected result. Name anything CI doesn't cover that you verified locally (`claudette-tauri` tests, ESLint, Windows) or couldn't.
   - **Checklist:** the template's checklist, ticked honestly

6. **Push and create** — Push the branch and open the PR:
   - `git push -u origin HEAD`
   - Write the body to a file outside the repo and pass it with `gh pr create --title "<title>" --body-file <file>`; add `--draft` if `$ARGUMENTS` is `draft`
   - Copilot reviews every push, drafts included, and pushes dismiss approvals, so batch follow-up fixes into one push

7. **Return the PR URL** to the user when done.
