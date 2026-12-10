import { describe, expect, it } from "vitest";
import type { ReviewerReport, WorkerReport } from "../../../types/factory";
import { findingLocation, hasDetails, parseReport } from "./reportModel";

const worker: WorkerReport = {
  status: "completed",
  prUrl: null,
  branch: "factory/t1",
  checks: [
    { command: "make test", passed: true, summary: "312 passed" },
    { command: "make lint", passed: false, summary: "2 warnings" },
  ],
  decisions: ["Kept the old column"],
  unverified: ["Windows"],
  summary: "Done",
};

const merged: ReviewerReport = {
  verdict: "changes_requested",
  summary: "2 of 3 reviewers reported",
  blocking: [
    {
      path: "src/a.rs",
      line: 12,
      scenario: "An empty list panics",
      fix: "Return early",
      priority: "P1",
      category: "correctness",
      raisedBy: ["codex/gpt-x", "anthropic/opus"],
      sources: ["codex/gpt-x-1", "anthropic/opus-2"],
    },
  ],
  nits: ["Rename x"],
  risksChecked: [{ risk: "Migrations", status: "checked, none" }],
  dropped: [{ source: "anthropic/opus-1", reason: "No concrete failure" }],
};

describe("parseReport", () => {
  it("reads a worker report's checks, unverified items and decisions", () => {
    expect(parseReport(worker)).toEqual({
      kind: "worker",
      checks: worker.checks,
      unverified: ["Windows"],
      decisions: ["Kept the old column"],
    });
  });

  it("reads a consolidated report with priority, category, who raised a finding and what was dropped", () => {
    const view = parseReport(merged);
    expect(view).toEqual({
      kind: "review",
      verdict: "changes_requested",
      blocking: [
        {
          path: "src/a.rs",
          line: 12,
          scenario: "An empty list panics",
          fix: "Return early",
          priority: "P1",
          category: "correctness",
          raisedBy: ["codex/gpt-x", "anthropic/opus"],
          sources: ["codex/gpt-x-1", "anthropic/opus-2"],
        },
      ],
      nits: ["Rename x"],
      risksChecked: [{ risk: "Migrations", status: "checked, none" }],
      dropped: [{ source: "anthropic/opus-1", reason: "No concrete failure" }],
    });
  });

  it("reads a report stored before the new fields existed, and one core wrote with empty fields left out", () => {
    const old = {
      verdict: "approve",
      summary: "Fine",
      blocking: [{ path: "src/b.rs", line: null, scenario: "s", fix: "f" }, { path: "src/c.rs", scenario: "s", fix: "f" }],
      nits: [],
      risksChecked: [],
    };
    const view = parseReport(old);
    expect(view?.kind).toBe("review");
    if (view?.kind !== "review") return;
    expect(view.blocking).toEqual([
      { path: "src/b.rs", line: null, scenario: "s", fix: "f", priority: null, category: null, raisedBy: [], sources: [] },
      { path: "src/c.rs", line: null, scenario: "s", fix: "f", priority: null, category: null, raisedBy: [], sources: [] },
    ]);
    expect(view.dropped).toEqual([]);
  });

  it("never throws on a malformed report and keeps what is usable", () => {
    const view = parseReport({
      verdict: "maybe",
      blocking: [null, 3, { path: 7, scenario: " only this ", priority: "p2", raisedBy: "codex", sources: [1, "a-1"] }, {}],
      nits: "none",
      risksChecked: [{ status: "no risk named" }, { risk: "Auth" }],
      dropped: [{ source: "a-2" }, "x"],
    });
    expect(view).toEqual({
      kind: "review",
      verdict: null,
      blocking: [
        { path: "", line: null, scenario: "only this", fix: "", priority: "P2", category: null, raisedBy: [], sources: ["a-1"] },
      ],
      nits: [],
      risksChecked: [{ risk: "Auth", status: "" }],
      dropped: [{ source: "a-2", reason: "" }],
    });
    expect(parseReport({ checks: [{ command: "x", passed: "yes" }] })).toEqual({
      kind: "worker",
      checks: [{ command: "x", passed: null, summary: "" }],
      unverified: [],
      decisions: [],
    });
  });

  it("is null for anything that is not a report", () => {
    for (const v of [null, undefined, "text", 3, [], { summary: "only a summary" }]) {
      expect(parseReport(v), JSON.stringify(v)).toBeNull();
    }
  });
});

describe("hasDetails", () => {
  it("is false when a report holds nothing beyond its summary", () => {
    expect(hasDetails(parseReport({ verdict: "approve", summary: "ok", blocking: [], nits: [], risksChecked: [] }))).toBe(false);
    expect(hasDetails(parseReport({ status: "completed", checks: [], decisions: [], unverified: [] }))).toBe(false);
    expect(hasDetails(null)).toBe(false);
    expect(hasDetails(parseReport(worker))).toBe(true);
    expect(hasDetails(parseReport({ verdict: "approve", dropped: [{ source: "a-1", reason: "r" }] }))).toBe(true);
  });
});

describe("findingLocation", () => {
  it("is path:line, or the path alone without a line", () => {
    expect(findingLocation({ path: "src/a.rs", line: 12 })).toBe("src/a.rs:12");
    expect(findingLocation({ path: "src/a.rs", line: null })).toBe("src/a.rs");
    expect(findingLocation({ path: "", line: 3 })).toBe("");
  });
});
