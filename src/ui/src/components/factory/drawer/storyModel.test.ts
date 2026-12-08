import { describe, expect, it } from "vitest";
import type { StoryEntry } from "../../../types/factory";
import { decisionEntry } from "./drawerFixtures";
import { findingLine, nextKey, storyRows } from "./storyModel";

const run = (over: Partial<Extract<StoryEntry, { kind: "run" }>> = {}): StoryEntry => ({
  kind: "run",
  run_id: "r1",
  role: "implement",
  role_kind: "implement",
  fix_round: null,
  backend_id: "claude",
  model: "sonnet",
  status: "completed",
  checks_passed: 5,
  checks_total: 6,
  unverified: 1,
  finished_at: "2026-12-08T13:38:00Z",
  at: "2026-12-08T12:40:00Z",
  ...over,
});

describe("storyRows", () => {
  it("keeps the backend's order and gives each entry its own row", () => {
    const entries: StoryEntry[] = [
      decisionEntry(1, 3, "Planned it", "touches payments"),
      run(),
      { kind: "stage_changed", event_id: 2, from: "in_flight", to: "in_review", at: "2026-12-08T13:40:00Z" },
      { kind: "change_request", event_id: 3, note: "rename x", at: "2026-12-08T14:00:00Z" },
    ];
    const rows = storyRows(entries);
    expect(rows.map((r) => r.tkey)).toEqual(["decision", "run_completed", "stage_from_to", "change_request"]);
    expect(rows.map((r) => r.at)).toEqual(entries.map((e) => e.at));
  });

  it("a decision carries its D-number and the lead's reason", () => {
    const [row] = storyRows([decisionEntry(1, 3, "Planned it", "touches payments")]);
    expect(row.label).toBe("D3");
    expect(row.quote).toBe("touches payments");
    expect(row.glyph).toEqual({ kind: "icon", icon: "flag" });
  });

  it("a decision with no number or reason has neither", () => {
    const [row] = storyRows([{ ...decisionEntry(1, 0, "x"), seq: null } as StoryEntry]);
    expect(row.label).toBeNull();
    expect(row.quote).toBeNull();
  });

  it("a run row names its outcome, checks and agent, and can open its report", () => {
    const [row] = storyRows([run({ status: "failed" })]);
    expect(row.tkey).toBe("run_failed");
    expect(row.glyph).toEqual({ kind: "state", state: "stopped" });
    expect(row.checks).toEqual({ passed: 5, total: 6, unverified: 1 });
    expect(row.agent).toEqual({ backend: "claude", model: "sonnet" });
    expect(row.runId).toBe("r1");
  });

  it("a run with no checks has none to show, and a fix run carries its round", () => {
    const [row] = storyRows([run({ checks_total: 0, checks_passed: 0, unverified: 0, role_kind: "fix", fix_round: 2 })]);
    expect(row.checks).toBeNull();
    expect(row.params.fix).toBe(2);
  });

  it("a review round lists its blocking findings as P1 path:line one-liners", () => {
    const [row] = storyRows([
      {
        kind: "review_round",
        round: 1,
        run_ids: ["a", "b"],
        tally: { reviewers: 2, reported: 2, approve: 0, changes_requested: 2, reading: 0, failed: 0, blocking: 2, verdict: "changes_requested" },
        findings: [
          { priority: "P1", path: "webhook.ts", line: 88, scenario: "old secret\naccepted forever" },
          { priority: null, path: "a.ts", line: null, scenario: "x" },
        ],
        finished_at: "2026-12-08T14:40:00Z",
        at: "2026-12-08T14:00:00Z",
      },
    ]);
    expect(row.tkey).toBe("round_changes");
    expect(row.glyph).toEqual({ kind: "state", state: "stopped" });
    expect(row.findings).toEqual([
      { priority: "P1", location: "webhook.ts:88", text: "old secret accepted forever" },
      { priority: null, location: "a.ts", text: "x" },
    ]);
  });

  it("a finding the loop does not block on is tagged, and the line counts open_blocking", () => {
    const [row] = storyRows([
      {
        kind: "review_round",
        round: 1,
        run_ids: [],
        tally: { reviewers: 3, reported: 3, approve: 2, changes_requested: 1, reading: 0, failed: 0, blocking: 1, open_blocking: 0, verdict: "changes_requested" },
        findings: [
          { priority: "P2", path: "a.ts", line: 1, scenario: "x", blocking: false },
          { priority: "P1", path: "b.ts", line: 2, scenario: "y", blocking: true },
        ],
        finished_at: "2026-12-08T14:40:00Z",
        at: "2026-12-08T14:00:00Z",
      },
    ]);
    expect(row.params.blocking).toBe(0);
    expect(row.findings.map((f) => f.notBlocking)).toEqual([true, undefined]);
  });

  it("a round still being read is running, an approved one done, one nobody reported on stopped", () => {
    const base = {
      kind: "review_round" as const,
      round: 2,
      run_ids: [],
      findings: [],
      at: "2026-12-08T15:31:00Z",
    };
    const tally = { reviewers: 2, reported: 0, approve: 0, changes_requested: 0, reading: 0, failed: 0, blocking: 0, verdict: null };
    const [running, approved, none] = storyRows([
      { ...base, tally: { ...tally, reading: 2 }, finished_at: null },
      { ...base, tally: { ...tally, reported: 2, approve: 2, verdict: "approve" }, finished_at: "x" },
      { ...base, tally: { ...tally, failed: 2 }, finished_at: "x" },
    ]);
    expect([running.tkey, approved.tkey, none.tkey]).toEqual(["round_running", "round_approve", "round_no_report"]);
    expect(running.glyph).toEqual({ kind: "state", state: "running" });
    expect(approved.glyph).toEqual({ kind: "state", state: "done" });
  });

  it("an owner action is open until it was done", () => {
    const [open, done] = storyRows([
      { kind: "owner_action", event_id: 1, summary: "Add the key", approval: false, done_at: null, at: "a" },
      { kind: "owner_action", event_id: 2, summary: "Add the key", approval: false, done_at: "b", at: "a" },
    ]);
    expect([open.tkey, done.tkey]).toEqual(["owner_action_open", "owner_action_done"]);
  });
});

describe("member ask rows", () => {
  type Ask = Extract<StoryEntry, { kind: "member_ask" }>;
  const ask = (over: Partial<Ask>): StoryEntry => ({
    kind: "member_ask",
    event_id: 7,
    ask_id: "a1",
    run_id: "r1",
    at: "2026-12-08T13:00:00Z",
    subject: "cargo test",
    ask_kind: "command",
    phase: "raised",
    ...over,
  });

  it("raised: a question and a command read differently", () => {
    const [q, c] = storyRows([ask({ ask_kind: "question", subject: "cursor?" }), ask({})]);
    expect([q.tkey, c.tkey]).toEqual(["ask_raised_question", "ask_raised_command"]);
    expect(q.params).toEqual({ subject: "cursor?" });
  });

  it("decided: the decision picks the line and the lead's reason is quoted", () => {
    const rows = storyRows([
      ask({ phase: "decided", decision: "allow_once", reason: "read-only" }),
      ask({ phase: "decided", decision: "refuse" }),
      ask({ phase: "decided", decision: "answer", ask_kind: "question" }),
      ask({ phase: "decided", decision: "something_new" }),
    ]);
    expect(rows.map((r) => r.tkey)).toEqual([
      "ask_decided_allow_once",
      "ask_decided_refuse",
      "ask_decided_answer",
      "ask_decided",
    ]);
    expect(rows[0].quote).toBe("read-only");
    expect(rows[1].quote).toBeNull();
  });

  it("escalated: says why and whether the owner was asked or the request was refused", () => {
    const rows = storyRows([
      ask({ phase: "escalated", decision: "timeout", outcome: "owner" }),
      ask({ phase: "escalated", decision: "lead_unavailable", outcome: "owner" }),
      ask({ phase: "escalated", decision: "ask_owner", outcome: "refused", reason: "not sure" }),
      ask({ phase: "escalated", decision: "unknown", outcome: "refused" }),
      ask({ phase: "escalated", outcome: null }),
    ]);
    expect(rows.map((r) => r.tkey)).toEqual([
      "ask_escalated_owner_timeout",
      "ask_escalated_owner_lead_unavailable",
      "ask_escalated_refused_ask_owner",
      "ask_escalated_refused",
      "ask_generic",
    ]);
    expect(rows[2].quote).toBe("not sure");
    expect(rows[0].glyph).toEqual({ kind: "state", state: "needs-you" });
  });

  it("an outcome or phase this version does not know reads as a generic line, never a raw key", () => {
    const rows = storyRows([
      ask({ phase: "escalated", decision: "timeout", outcome: "something_new" }),
      ask({ phase: "escalated", decision: "timeout", outcome: "withdrawn" }),
      ask({ phase: "brand_new" }),
    ]);
    expect(rows.map((r) => r.tkey)).toEqual(["ask_generic", "ask_withdrawn", "ask_generic"]);
  });

  it("withdrawn", () => {
    expect(storyRows([ask({ phase: "withdrawn" })])[0].tkey).toBe("ask_withdrawn");
  });
});

describe("findingLine", () => {
  it("is the path alone when the finding names no line", () => {
    expect(findingLine({ priority: "P0", path: "a.rs", line: null, scenario: "boom" }).location).toBe("a.rs");
  });
});

describe("nextKey", () => {
  const next = (kind: "approve" | "review", merge: boolean) => ({ kind, owner_asked: true, merge_after_approval: merge, risky: false });
  it("says the pull request is merged after approval only when approval merges", () => {
    expect(nextKey(next("approve", true))).toBe("approve_merge");
    expect(nextKey(next("approve", false))).toBe("approve");
    expect(nextKey(next("review", true))).toBe("review");
  });
});
