import { describe, expect, it } from "vitest";
import type { FactoryEvent } from "../../../types/factory";
import { makeRun } from "../testFixtures";
import { reviewRounds, taskHistory } from "./reviewRounds";

let nextId = 1;
function note(event: string, groupId: string, data: Record<string, unknown>, over: Partial<FactoryEvent> = {}): FactoryEvent {
  return {
    id: nextId++,
    factory_id: "f1",
    task_id: "t",
    run_id: groupId,
    kind: "note",
    seq: null,
    body: "",
    data: { event, group_id: groupId, ...data },
    created_at: "2026-11-25T02:00:00Z",
    ...over,
  };
}

const review = (id: string, at = "2026-11-25T02:00:01Z", over = {}) =>
  makeRun(id, "t", { role: "review", role_kind: "review", created_at: at, ...over });

const tallies = [
  { label: "codex/gpt-x", run_id: "m1", status: "completed", verdict: "changes_requested", blocking: 2 },
  { label: "anthropic/opus", run_id: "m2", status: "completed", verdict: "approve", blocking: 0 },
  { label: "agy/gem", run_id: "m3", status: "failed", fallback_from: "agy/pro" },
];

describe("reviewRounds", () => {
  it("joins a merge run to its members through the group's notes, by run id", () => {
    const runs = [
      makeRun("w", "t", { created_at: "2026-11-25T01:00:00Z" }),
      review("m1"),
      review("m2"),
      review("m3", "2026-11-25T02:00:01Z", { status: "failed" }),
      makeRun("merge", "t", { role: "review", role_kind: "merge_review", created_at: "2026-11-25T03:00:00Z" }),
    ];
    const events = [
      note("review_group", "g1", { members: ["m1", "m2", "m3"], role_id: "review" }),
      note("review_group_merging", "g1", { members: ["m1", "m2", "m3"], merge_run_id: "merge", tallies }),
    ];
    const [round, ...rest] = reviewRounds(runs, events, "t");
    expect(rest).toEqual([]);
    expect(round.state).toBe("merging");
    expect(round.mergeRun?.id).toBe("merge");
    expect(round.members.map((m) => [m.runId, m.run?.id, m.label, m.fallbackFrom])).toEqual([
      ["m1", "m1", "codex/gpt-x", null],
      ["m2", "m2", "anthropic/opus", null],
      ["m3", "m3", "agy/gem", "agy/pro"],
    ]);
    // Two of the three handed in a report.
    expect(round.reported).toBe(2);

    const history = taskHistory(runs, events, "t");
    expect(history.map((e) => (e.kind === "run" ? e.run.id : `round:${e.round.groupId}`))).toEqual(["w", "round:g1"]);
  });

  it("resolves a consolidated report's source ids to the members' own findings", () => {
    const f = (path: string) => ({ path, line: 1, scenario: `in ${path}`, fix: "f" });
    const runs = [
      review("m1", undefined, { report: { verdict: "changes_requested", blocking: [f("a.rs"), f("b.rs")] } }),
      review("m2", undefined, { report: { verdict: "changes_requested", blocking: [f("c.rs")] } }),
      makeRun("merge", "t", { role_kind: "merge_review", created_at: "2026-11-25T03:00:00Z" }),
    ];
    const events = [
      note("review_group_merging", "g1", {
        members: ["m1", "m2"],
        merge_run_id: "merge",
        // A label that itself ends in a number and a `#n` duplicate label.
        labels: [["codex/gpt-5", "m1"], ["codex/gpt-5#2", "m2"]],
        sources: [
          { id: "codex/gpt-5-1", label: "codex/gpt-5" },
          { id: "codex/gpt-5-2", label: "codex/gpt-5" },
          { id: "codex/gpt-5#2-1", label: "codex/gpt-5#2" },
          { id: "codex/gpt-5#2-9", label: "codex/gpt-5#2" },
          { id: "gone/x-1", label: "gone/x" },
        ],
      }),
    ];
    const [round] = reviewRounds(runs, events, "t");
    expect(Object.fromEntries(Object.entries(round.sources).map(([id, s]) => [id, [s.label, s.finding.path]]))).toEqual({
      "codex/gpt-5-1": ["codex/gpt-5", "a.rs"],
      "codex/gpt-5-2": ["codex/gpt-5", "b.rs"],
      "codex/gpt-5#2-1": ["codex/gpt-5#2", "c.rs"],
    });
  });

  it("a round still open lists its members and has no result", () => {
    const [round] = reviewRounds([review("m1")], [note("review_group", "g1", { members: ["m1", "m2"] })], "t");
    expect(round.state).toBe("pending");
    expect(round.mergeRun).toBeNull();
    expect(round.reported).toBeNull();
    // m2 is sealed but not planned yet: listed, with no run.
    expect(round.members.map((m) => [m.runId, m.run?.id ?? null])).toEqual([["m1", "m1"], ["m2", null]]);
  });

  it("a round resolved without a merge names the one report that stands", () => {
    const events = [
      note("review_group", "g1", { members: ["m1", "m2"] }),
      note("review_group_resolved", "g1", {
        outcome: "single",
        result_run_id: "m2",
        failed: ["m1"],
        members: ["m1", "m2"],
        tallies: [tallies[2], tallies[1]].map((t, i) => ({ ...t, run_id: `m${i + 1}` })),
      }),
    ];
    const [round] = reviewRounds([review("m1", undefined, { status: "failed" }), review("m2")], events, "t");
    expect(round.state).toBe("single");
    expect(round.members.map((m) => m.isResult)).toEqual([false, true]);
    expect(round.reported).toBe(1);
  });

  it("keeps the reason of a round that was not merged or never started", () => {
    const refused = reviewRounds(
      [review("m1"), review("m2")],
      [
        note("review_group", "g1", { members: ["m1", "m2"] }),
        note("review_group_resolved", "g1", { outcome: "merge_refused", valid: ["m1", "m2"], reason: "the factory is completed" }),
      ],
      "t",
    )[0];
    expect([refused.state, refused.reason]).toEqual(["merge_refused", "the factory is completed"]);
  });

  it("lists a member that never got a run, with why", () => {
    const events = [
      note("review_group", "g1", { members: ["m1", "m2"] }),
      note("review_member_unplanned", "g1", { label: "agy/gem", reason: "duplicate of the fallback" }, { run_id: "m2" }),
    ];
    const [round] = reviewRounds([review("m1")], events, "t");
    expect(round.members[1]).toMatchObject({ runId: "m2", run: null, label: "agy/gem", status: "duplicate of the fallback" });
  });

  it("rebuilds a round from its resolving note when the seal is not among the events", () => {
    const events = [note("review_group_merging", "g1", { members: ["m1", "m2"], merge_run_id: "merge", tallies })];
    const runs = [review("m1"), review("m2"), makeRun("merge", "t", { role_kind: "merge_review", created_at: "2026-11-25T03:00:00Z" })];
    const [round] = reviewRounds(runs, events, "t");
    expect(round.members.map((m) => m.runId)).toEqual(["m1", "m2"]);
    expect(round.sealedAt).toBe("2026-11-25T02:00:01Z");
  });

  it("does not guess: without the notes, runs are listed one by one", () => {
    const runs = [
      review("m1"),
      review("m2"),
      makeRun("merge", "t", { role_kind: "merge_review", choice_reason: "merge of review-group-g1", created_at: "2026-11-25T03:00:00Z" }),
    ];
    expect(reviewRounds(runs, [], "t")).toEqual([]);
    expect(taskHistory(runs, [], "t").map((e) => e.kind)).toEqual(["run", "run", "run"]);
  });

  it("ignores another task's rounds and notes that are not group notes", () => {
    const events = [
      note("review_group", "g2", { members: ["x1", "x2"] }, { task_id: "other" }),
      note("fallback_used", "m1", { from_label: "a/b" }),
      { ...note("review_group", "g3", { members: ["y"] }), data: "not an object" },
      { ...note("review_group", "g4", { members: ["z"] }), kind: "decision" as const },
    ];
    expect(reviewRounds([review("m1")], events, "t")).toEqual([]);
  });

  it("orders two rounds on one task, and the fix run between them, by time", () => {
    const runs = [
      review("a1", "2026-11-25T02:00:01Z"),
      review("a2", "2026-11-25T02:00:01Z"),
      makeRun("fix", "t", { role_kind: "fix", created_at: "2026-11-25T04:00:00Z" }),
      review("b1", "2026-11-25T05:00:01Z"),
      review("b2", "2026-11-25T05:00:01Z"),
    ];
    const events = [
      note("review_group", "g1", { members: ["a1", "a2"] }),
      note("review_group", "g2", { members: ["b1", "b2"] }, { created_at: "2026-11-25T05:00:00Z" }),
    ];
    expect(taskHistory(runs, events, "t").map((e) => e.key)).toEqual(["g1", "fix", "g2"]);
  });
});
