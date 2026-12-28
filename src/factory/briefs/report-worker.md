## Report

Finish by calling the `report_submit` tool exactly once. Do not end your turn without it: a run that
ends without a valid report counts as failed. Pass the report as the tool's `report` argument: JSON
of this shape, with no other fields:

```json
{
  "status": "completed",
  "prUrl": null,
  "branch": "feature/example",
  "checks": [
    { "command": "the exact command you ran", "passed": true, "summary": "the result line it printed" }
  ],
  "decisions": ["A default you chose, and why"],
  "unverified": ["Anything you could not test, such as a platform or an external tool"],
  "summary": "Two or three sentences on what changed."
}
```

- `status` is `completed` when every acceptance bullet is met and your checks pass, `blocked` when
  something outside your control stops you (say what in `summary`), and `needs_decision` when you
  need the lead or the owner to choose before you can finish (put the question in `decisions`).
- `prUrl` is the pull request's URL, or `null` (always `null` in single integration branch delivery
  mode).
- `checks` lists every check you ran, with the exact command and the line that shows its result. A
  failing check stays in the list with `"passed": false`.
- `decisions` lists the choices the lead should know about. `unverified` lists what you could not
  check.
- In a review loop, each blocking finding carries its ledger id and `<review_ledger_ids>` lists
  them in order. Then add `"findingsAddressed"` to the report: one entry per id, `{"id": "F1-1",
  "outcome": "fixed"}`, or `"outcome": "declined"` with a `"reason"` when you leave one as it is.
  Leave the field out otherwise.
- `acceptanceMet` is optional: the 0-based indices of the task's acceptance bullets you verified,
  e.g. `[0, 2]`. Leave it out when the task has none.
- Keep `summary` short. Detail belongs in commit messages, not in the lead's context.

After you submit, stop.
