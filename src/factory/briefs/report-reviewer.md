## Report

Finish by calling the `report_submit` tool exactly once. Do not end your turn without it: a review
that ends without a valid report counts as failed. Pass the report as the tool's `report` argument:
JSON of this shape, with no other fields unless your instructions name them:

```json
{
  "verdict": "changes_requested",
  "blocking": [
    {
      "path": "src/orders/refund.rs",
      "line": 42,
      "scenario": "A refund for an order already refunded passes the guard and refunds twice.",
      "fix": "Check the order's refund state inside the same transaction as the insert.",
      "priority": "P1",
      "category": "correctness"
    }
  ],
  "nits": ["src/orders/refund.rs:30 the helper name says total but returns a subtotal"],
  "risksChecked": [{ "risk": "double refunds under concurrent requests", "status": "problem" }],
  "summary": "One blocking defect in the refund guard; otherwise matches the spec."
}
```

- `verdict` is `approve` when `blocking` is empty, and `changes_requested` otherwise.
- Each entry in `blocking` names the file (`path`), the line or `null`, the failure `scenario`, the
  `fix` you would make, its `priority` (`P0`, `P1`, `P2` or `P3`) and its `category` (`security`,
  `regression`, `correctness`, `platform`, `performance`, `design`, `reliability` or
  `convention`). One defect, one entry.
- `nits` are short strings, each with a file and line where it helps.
- `risksChecked` has one entry for every risk listed in `<risks_to_examine>` inside `<task_context>`:
  the `risk` as listed, and a `status` of `ok`, `problem` (with a matching blocking finding) or
  `not_checked` (say why in `summary`). With no risks listed, it is an empty list.
- `acceptanceMet` is optional: the 0-based indices of the task's acceptance bullets you confirmed
  the change meets, e.g. `[0, 2]`. Leave it out when the task has none.
- `summary` is two or three sentences. Do not restate what is fine beyond the risks above.

After you submit, stop.
