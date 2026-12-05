import { describe, expect, it } from "vitest";
import {
  attentionFlagsByWorkspace,
  cardStatus,
  deriveNeedsYou,
  filterEntries,
  groupCost,
  groupEntries,
  isTodayCell,
  medianBucket,
  planSummary,
  statusBucket,
  statusFilterCounts,
  type DashboardEntry,
  type NeedsYouInput,
} from "./dashboardModel";

function entry(id: string, overrides: Partial<DashboardEntry> = {}): DashboardEntry {
  return {
    id,
    name: `ws-${id}`,
    branch: `feat/${id}`,
    repoId: "r1",
    repoName: "claudette",
    status: "idle",
    lastUsed: "2026-12-01T00:00:00Z",
    ...overrides,
  };
}

describe("statusBucket", () => {
  it("maps glyph states to chips, with done and plan both under To review", () => {
    expect(statusBucket("running")).toBe("running");
    expect(statusBucket("needs-you")).toBe("needs-you");
    expect(statusBucket("plan")).toBe("review");
    expect(statusBucket("done")).toBe("review");
    expect(statusBucket("stopped")).toBe("failed");
    expect(statusBucket("idle")).toBe("idle");
  });
});

describe("cardStatus", () => {
  const none = { question: false, plan: false };
  it("puts a question ahead of a plan ahead of running", () => {
    expect(cardStatus("Running", { question: true, plan: true }, false)).toBe("needs-you");
    expect(cardStatus("Running", { question: false, plan: true }, false)).toBe("plan");
    expect(cardStatus("Running", none, false)).toBe("running");
  });

  it("shows done only once the agent is no longer busy", () => {
    expect(cardStatus("Idle", none, true)).toBe("done");
    expect(cardStatus("Running", none, true)).toBe("running");
  });

  it("reads stopped and errored agents as failed", () => {
    expect(statusBucket(cardStatus("Stopped", none, false))).toBe("failed");
    expect(statusBucket(cardStatus({ Error: "boom" }, none, false))).toBe("failed");
  });
});

describe("deriveNeedsYou", () => {
  const input: NeedsYouInput = {
    workspaces: [{ id: "w1" }, { id: "w2" }, { id: "w3" }],
    sessionsByWorkspace: {
      w1: [{ id: "s1" }, { id: "s1b" }],
      w2: [{ id: "s2" }],
      w3: [{ id: "s3" }],
      archived: [{ id: "sx" }],
    },
    agentQuestions: {
      s1: { questions: [{ question: "Rotate on every use?" }] },
      sx: { questions: [{ question: "Not active" }] },
    },
    agentApprovals: { s1b: {} },
    planApprovals: { s2: {} },
  };

  it("lists questions, approvals and plans of active workspaces in order", () => {
    expect(deriveNeedsYou(input)).toEqual([
      { kind: "question", workspaceId: "w1", sessionId: "s1", summary: "Rotate on every use?" },
      { kind: "approval", workspaceId: "w1", sessionId: "s1b", summary: "" },
      { kind: "plan", workspaceId: "w2", sessionId: "s2", summary: "" },
    ]);
  });

  it("summarizes a plan from its first meaningful line", () => {
    const items = deriveNeedsYou({
      ...input,
      agentQuestions: {},
      agentApprovals: {},
      planApprovals: { s2: { planContent: "\n## Add a child_runs table\n- step" } },
    });
    expect(items).toEqual([
      { kind: "plan", workspaceId: "w2", sessionId: "s2", summary: "Add a child_runs table" },
    ]);
    expect(planSummary(null)).toBe("");
  });

  it("is empty when nothing is pending", () => {
    expect(
      deriveNeedsYou({ ...input, agentQuestions: {}, agentApprovals: {}, planApprovals: {} }),
    ).toEqual([]);
  });

  it("feeds the card flags from the same list", () => {
    const flags = attentionFlagsByWorkspace(input);
    expect(flags.get("w1")).toEqual({ question: true, plan: false });
    expect(flags.get("w2")).toEqual({ question: false, plan: true });
    expect(flags.has("w3")).toBe(false);
  });
});

describe("filtering", () => {
  const entries = [
    entry("a", { status: "running", name: "usage-panel" }),
    entry("b", { status: "plan", branch: "chore/migration-41" }),
    entry("c", { status: "done", repoName: "claudette-site", repoId: "r2" }),
    entry("d", { status: "stopped" }),
    entry("e", { status: "needs-you" }),
    entry("f", { status: "idle" }),
  ];

  it("searches name, branch and project, case-insensitively", () => {
    expect(filterEntries(entries, "USAGE", "all").map((e) => e.id)).toEqual(["a"]);
    expect(filterEntries(entries, "migration", "all").map((e) => e.id)).toEqual(["b"]);
    expect(filterEntries(entries, "site", "all").map((e) => e.id)).toEqual(["c"]);
    expect(filterEntries(entries, "  ", "all")).toHaveLength(6);
  });

  it("filters by chip, To review covering done and plan", () => {
    expect(filterEntries(entries, "", "review").map((e) => e.id)).toEqual(["b", "c"]);
    expect(filterEntries(entries, "", "failed").map((e) => e.id)).toEqual(["d"]);
  });

  it("counts chips over the search results", () => {
    expect(statusFilterCounts(entries, "")).toEqual({
      all: 6,
      running: 1,
      "needs-you": 1,
      review: 2,
      failed: 1,
      idle: 1,
    });
    expect(statusFilterCounts(entries, "claudette-site")).toMatchObject({ all: 1, review: 1, running: 0 });
  });
});

describe("groupEntries", () => {
  const entries = [
    entry("a", { status: "idle", lastUsed: "2026-12-03T00:00:00Z" }),
    entry("b", { status: "running", repoId: "r2", repoName: "site" }),
    entry("c", { status: "idle", lastUsed: "2026-12-04T00:00:00Z" }),
    entry("d", { status: "needs-you" }),
  ];

  it("groups by project in repo order, sorting cards by status then recency", () => {
    const groups = groupEntries(entries, "project", ["r2", "r1"]);
    expect(groups.map((g) => g.key)).toEqual(["r2", "r1"]);
    expect(groups[1].title).toBe("claudette");
    expect(groups[1].entries.map((e) => e.id)).toEqual(["d", "c", "a"]);
    expect(groups[1].summary).toEqual([
      { status: "needs-you", count: 1 },
      { status: "idle", count: 2 },
    ]);
  });

  it("groups by status in status order", () => {
    expect(groupEntries(entries, "status").map((g) => g.key)).toEqual(["needs-you", "running", "idle"]);
  });

  it("keeps one untitled group for none, and no group when empty", () => {
    const groups = groupEntries(entries, "none");
    expect(groups).toHaveLength(1);
    expect(groups[0].entries.map((e) => e.id)).toEqual(["d", "b", "c", "a"]);
    expect(groupEntries([], "none")).toEqual([]);
  });
});

describe("groupCost", () => {
  it("sums known costs and hides the total when costs are unavailable", () => {
    expect(groupCost([{ id: "a" }, { id: "b" }], { a: 1.5, b: 2 })).toBe(3.5);
    expect(groupCost([{ id: "a" }], {})).toBeNull();
    expect(groupCost([{ id: "a" }], null)).toBeNull();
  });
});

describe("analytics helpers", () => {
  it("finds today's heatmap cell in week 0 on today's weekday", () => {
    const wed = new Date(2026, 11, 2); // a Wednesday
    expect(isTodayCell({ week: 0, dow: 3 }, wed)).toBe(true);
    expect(isTodayCell({ week: 1, dow: 3 }, wed)).toBe(false);
    expect(isTodayCell({ week: 0, dow: 2 }, wed)).toBe(false);
  });

  it("names the bucket holding the median session", () => {
    expect(medianBucket([490, 239, 138, 67, 14, 5, 0, 0])).toBe(0);
    expect(medianBucket([100, 300, 50, 0, 0, 0, 0, 0])).toBe(1);
    expect(medianBucket([0, 0, 3, 0, 0, 0, 0, 0])).toBe(2);
    expect(medianBucket([0, 0, 0, 0, 0, 0, 0, 0])).toBe(-1);
  });
});
