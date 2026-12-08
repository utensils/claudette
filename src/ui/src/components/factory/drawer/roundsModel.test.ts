import { describe, expect, it } from "vitest";
import { makeFinding, makeReviewer, makeRound, waitingRound } from "./drawerFixtures";
import { askModel, ledgerRows, roundsTable, runningRound, waitingRound as findWaiting } from "./roundsModel";

describe("roundsTable", () => {
  it("is null for a task with no round records, so the legacy history stays", () => {
    expect(roundsTable([])).toBeNull();
  });

  it("has one column per reviewer, in order of first appearance, and a row per round", () => {
    const table = roundsTable([
      makeRound(1, { reviewers: [makeReviewer("Codex"), makeReviewer("Claude")] }),
      makeRound(2, { reviewers: [makeReviewer("Claude"), makeReviewer("Antigravity")] }),
    ])!;
    expect(table.columns).toEqual(["Codex", "Claude", "Antigravity"]);
    expect(table.rows.map((r) => r.round)).toEqual([1, 2]);
    // A reviewer that was not on the panel that round has no cell.
    expect(table.rows[1].cells.map((c) => c.kind)).toEqual(["none", "approve", "approve"]);
  });

  it("reviewer cells: approve, N blocking, the category when single, reading and no report", () => {
    const table = roundsTable([
      makeRound(1, {
        reviewers: [
          makeReviewer("A"),
          makeReviewer("B", { verdict: "changes_requested", blocking: 2 }),
          makeReviewer("C", { verdict: "changes_requested", blocking: 1, categories: ["auth"] }),
          makeReviewer("D", { verdict: "changes_requested", blocking: 2, categories: ["auth", "perf"] }),
          makeReviewer("E", { verdict: undefined }),
        ],
      }),
      makeRound(2, { resolved: false, reviewers: [makeReviewer("A", { verdict: undefined })] }),
    ])!;
    expect(table.rows[0].cells).toEqual([
      { kind: "approve" },
      { kind: "blocking", count: 2, category: null },
      { kind: "blocking", count: 1, category: "auth" },
      { kind: "blocking", count: 2, category: null },
      { kind: "no_report" },
    ]);
    expect(table.rows[1].cells).toEqual([{ kind: "reading" }, { kind: "none" }, { kind: "none" }, { kind: "none" }, { kind: "none" }]);
  });

  it("the merged cell says how many findings two reviewers raised, and what became of them", () => {
    const table = roundsTable([
      makeRound(1, {
        merged: { blocking: 3, nits: 0, dropped: 0 },
        findings: ["F1", "F2", "F3"],
        ledger: [
          makeFinding("F1", { raised_by: ["Codex", "Claude"], outcome: "fixed" }),
          makeFinding("F2", { outcome: "fixed" }),
          makeFinding("F3", { outcome: "fixed" }),
        ],
      }),
    ])!;
    const m = table.rows[0].merged;
    expect(m.blocking).toBe(3);
    expect(m.shared).toBe(1);
    expect(m.sharedBy).toBe(2);
    expect(m.outcomes).toEqual([{ outcome: "fixed", count: 3 }]);
    expect(m.onFixOfRound).toBeNull();
  });

  it("an open finding written by the previous round's fix is 'on round n's fix'", () => {
    const table = roundsTable([waitingRound()])!;
    expect(table.rows[0].merged.onFixOfRound).toBe(2);
    expect(table.rows[0].state).toBe("needs-you");
  });

  it("a finding open on original code is not blamed on a fix", () => {
    const table = roundsTable([
      waitingRound({ ledger: [makeFinding("F4", { round_raised: 3, on_fix_code: false })] }),
    ])!;
    expect(table.rows[0].merged.onFixOfRound).toBeNull();
  });

  it("row state: done, running while the reviewers are out, needs-you while waiting", () => {
    const table = roundsTable([makeRound(1), makeRound(2, { resolved: false }), waitingRound()])!;
    expect(table.rows.map((r) => r.state)).toEqual(["done", "running", "needs-you"]);
    expect(table.rows[1].merged.pending).toBe(true);
  });

  it("a round still out reads the finished reviewers' reports from their runs", () => {
    const round = makeRound(2, { resolved: false, reviewers: [makeReviewer("A", { run_id: "ra", verdict: undefined }), makeReviewer("B", { run_id: "rb", verdict: undefined })] });
    const live = new Map([["ra", { verdict: "changes_requested" as const, blocking: 2 }]]);
    expect(roundsTable([round], live)!.rows[0].cells).toEqual([{ kind: "blocking", count: 2, category: null }, { kind: "reading" }]);
  });

  it("an abandoned round is stopped even though it never resolved", () => {
    expect(roundsTable([makeRound(1, { resolved: false, abandoned: true })])!.rows[0].state).toBe("stopped");
  });

  it("growth and cost come with the round", () => {
    const [row] = roundsTable([waitingRound()])!.rows;
    expect(row.growth).toEqual({ originalLines: 412, fixLines: 188, onFixCode: 1, blocking: 1 });
    expect(row.cost).toBe(1.2);
  });
});

describe("loop-aware blocking", () => {
  it("the merged cell does not count an open finding the loop does not block on", () => {
    const base = {
      merged: { blocking: 2, nits: 0, dropped: 0 },
      findings: ["F1", "F2"],
      ledger: [makeFinding("F1", { outcome: "open" }), makeFinding("F2", { outcome: "open" })],
    };
    const details = [
      { id: "F1", priority: "P1" as const, outcome: "open" as const, blocking: true },
      { id: "F2", priority: "P2" as const, outcome: "open" as const, blocking: false },
    ];
    const aware = roundsTable([makeRound(1, { ...base, finding_details: details })])!.rows[0];
    expect(aware.merged.blocking).toBe(1);
    expect(aware.ledger.map((f) => f.blocking)).toEqual([true, false]);
    // An older payload: no `blocking` on the details, the count stays.
    const old = roundsTable([makeRound(1, { ...base, finding_details: details.map(({ blocking: _b, ...d }) => d) })])!.rows[0];
    expect(old.merged.blocking).toBe(2);
  });
});

describe("ledgerRows", () => {
  it("shows id, priority, path:line, who raised it, dissent and the outcome with the round of the fix", () => {
    const round = makeRound(2, {
      ledger: [
        makeFinding("F1", {
          raised_by: ["Codex", "Claude"],
          dissent: [
            { reviewer: "Antigravity", priority: "P2", dropped: false },
            { reviewer: "Gemini", dropped: true, reason: "no concrete failure" },
          ],
          outcome: "open",
        }),
        makeFinding("F2", { line: undefined, outcome: "open" }),
      ],
      finding_details: [
        { id: "F1", priority: "P1", outcome: "fixed", addressed_after_round: 1 },
        { id: "F2", priority: "P2", outcome: "declined", addressed_after_round: 2 },
      ],
    });
    const [f1, f2] = ledgerRows(round);
    expect(f1).toMatchObject({
      id: "F1",
      priority: "P1",
      location: "src/payments/webhook.ts:88",
      raisedBy: ["Codex", "Claude"],
      outcome: "fixed",
      addressedAfter: 1,
    });
    expect(f1.dissent).toEqual([
      { reviewer: "Antigravity", priority: "P2", dropped: false, reason: null },
      { reviewer: "Gemini", priority: null, dropped: true, reason: "no concrete failure" },
    ]);
    expect(f1.blocking).toBeNull();
    expect(f2).toMatchObject({ location: "src/payments/webhook.ts", outcome: "declined", addressedAfter: 2, priority: "P2" });
  });

  it("falls back to the ledger's own outcome when the round has no details", () => {
    const [f] = ledgerRows(makeRound(1, { ledger: [makeFinding("F1", { outcome: "carried" })] }));
    expect(f.outcome).toBe("carried");
    expect(f.addressedAfter).toBeNull();
  });
});

describe("waiting and running rounds", () => {
  it("finds the newest waiting round and the newest round still being read", () => {
    const rounds = [makeRound(1), makeRound(2, { resolved: false }), waitingRound({ round: 3 })];
    expect(findWaiting(rounds)?.round).toBe(3);
    expect(runningRound(rounds)?.round).toBe(2);
    expect(findWaiting([makeRound(1)])).toBeNull();
  });
});

describe("askModel", () => {
  it("offers the answers the backend lists, in the card's order, and names the next round", () => {
    const m = askModel(waitingRound({ options: ["take_over", "run_round", "accept"] }), [waitingRound()]);
    expect(m.options).toEqual(["run_round", "accept", "take_over"]);
    expect(m.nextRound).toBe(4);
    expect(m.rounds).toBe(3);
    expect(m.blockingLeft).toBe(1);
    expect(m.open.map((f) => f.id)).toEqual(["F4"]);
    expect(m.leadTake).toBe("one more round is fine");
    expect(m.numbers).toEqual({ original: 412, fixes: 188, onFixCode: 1, blocking: 1, cost: 1.2 });
  });

  it("does not offer one more round when the backend does not", () => {
    const m = askModel(waitingRound({ options: ["accept", "take_over"], run_round_offered: false }), []);
    expect(m.options).toEqual(["accept", "take_over"]);
    const odd = askModel(waitingRound({ options: ["run_round", "accept"], run_round_offered: false }), []);
    expect(odd.options).toEqual(["accept"]);
  });

  it("sums the cost of every round", () => {
    const m = askModel(waitingRound(), [makeRound(1, { round_cost_usd: 1.5 }), makeRound(2, { round_cost_usd: 0.7 }), waitingRound()]);
    expect(m.numbers?.cost).toBeCloseTo(3.4);
  });

  it("has no numbers when the round carries no growth", () => {
    expect(askModel(waitingRound({ growth: undefined }), []).numbers).toBeNull();
  });
});
