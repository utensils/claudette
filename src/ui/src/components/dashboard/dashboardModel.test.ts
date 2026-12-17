import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../stores/useAppStore";
import { syncSessionAttention } from "../../stores/slices/agentInteractionSlice";
import type { ChatSession } from "../../types/chat";
import type { Workspace } from "../../types/workspace";
import { subagentSessionKey } from "../../types/subagent";
import { workspaceRowBadge } from "../sidebar/workspaceRowState";
import {
  attentionFlagsByWorkspace,
  cardStatus,
  deriveNeedsYou,
  filterEntries,
  groupCost,
  groupEntries,
  isGroupOpen,
  isTodayCell,
  oldestAgeDays,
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
    expect(statusBucket("waiting")).toBe("idle");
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

  it("lists a session whose sub-agent waits for approval, once, keyed by connection", () => {
    const control = { tool_use_id: "t", tool_name: "Bash", input: {} };
    const items = deriveNeedsYou({
      workspaces: [{ id: "w1", remote_connection_id: null }, { id: "w2", remote_connection_id: "c1" }],
      sessionsByWorkspace: { w1: [{ id: "s1" }, { id: "s1b" }], w2: [{ id: "s2" }] },
      agentQuestions: {},
      agentApprovals: { s1b: {} },
      planApprovals: {},
      subagentControls: {
        [subagentSessionKey(null, "s1")]: [control, { ...control, tool_use_id: "t2" }],
        [subagentSessionKey(null, "s1b")]: [control],
        [subagentSessionKey("c1", "s2")]: [control],
        // A resolved control leaves an empty list behind.
        [subagentSessionKey(null, "s2")]: [],
      },
    });
    expect(items).toEqual([
      { kind: "approval", workspaceId: "w1", sessionId: "s1", summary: "" },
      { kind: "approval", workspaceId: "w1", sessionId: "s1b", summary: "" },
      { kind: "approval", workspaceId: "w2", sessionId: "s2", summary: "" },
    ]);
    expect(
      deriveNeedsYou({
        ...input,
        agentQuestions: {},
        agentApprovals: {},
        planApprovals: {},
        subagentControls: { [subagentSessionKey(null, "s1")]: [] },
      }),
    ).toEqual([]);
  });

  it("is empty when nothing is pending", () => {
    expect(
      deriveNeedsYou({ ...input, agentQuestions: {}, agentApprovals: {}, planApprovals: {} }),
    ).toEqual([]);
  });

  it("feeds the card flags from the same list", () => {
    // The attention fields the store writes alongside the pending maps.
    const flags = attentionFlagsByWorkspace({
      ...input,
      sessionsByWorkspace: {
        w1: [
          { id: "s1", needs_attention: true, attention_kind: "Ask" },
          { id: "s1b", needs_attention: true, attention_kind: "Ask" },
        ],
        w2: [{ id: "s2", needs_attention: true, attention_kind: "Plan" }],
        w3: [{ id: "s3" }],
      },
    });
    expect(flags.get("w1")).toEqual({ question: true, plan: false });
    expect(flags.get("w2")).toEqual({ question: false, plan: true });
    expect(flags.has("w3")).toBe(false);
  });
});

// --- One status derivation for the sidebar row and the dashboard card ---

function storeWorkspace(id: string): Workspace {
  return {
    id,
    repository_id: "r1",
    name: `ws-${id}`,
    branch_name: `branch-${id}`,
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

function storeSession(id: string, wsId: string): ChatSession {
  return {
    id,
    workspace_id: wsId,
    session_id: null,
    name: `session-${id}`,
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: "2026-01-01T00:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
  };
}

const question = {
  sessionId: "",
  toolUseId: "q",
  questions: [{ question: "Which region?", options: [] }],
};
const plan = { sessionId: "", toolUseId: "p", planFilePath: null, allowedPrompts: [] };

/** Let the store write the session's attention fields, as it does live. */
function sync(sessionId: string) {
  const state = useAppStore.getState();
  useAppStore.setState({ sessionsByWorkspace: syncSessionAttention(state, sessionId, {}) });
}

/** The sidebar row's glyph and the dashboard card's glyph for one workspace. */
function sidebarAndCard(wsId: string) {
  const { workspaces, sessionsByWorkspace, agentQuestions, agentApprovals, planApprovals } =
    useAppStore.getState();
  const ws = workspaces.find((w) => w.id === wsId)!;
  const badge = workspaceRowBadge(sessionsByWorkspace[wsId], false, ws.agent_status);
  const flags = attentionFlagsByWorkspace({
    workspaces,
    sessionsByWorkspace,
    agentQuestions,
    agentApprovals,
    planApprovals,
  });
  return {
    sidebar: badge === "ask" ? "needs-you" : badge,
    card: cardStatus(ws.agent_status, flags.get(wsId) ?? { question: false, plan: false }, false),
  };
}

describe("card status follows the sidebar row", () => {
  beforeEach(() => {
    useAppStore.setState({
      workspaces: [storeWorkspace("w1"), storeWorkspace("w2")],
      sessionsByWorkspace: {
        w1: [storeSession("s1", "w1")],
        w2: [storeSession("s2a", "w2"), storeSession("s2b", "w2")],
      },
      agentQuestions: {},
      agentApprovals: {},
      planApprovals: {},
      subagentControls: {},
    });
  });

  it("reads a session holding both a plan and a question as plan on both", () => {
    useAppStore.setState({
      agentQuestions: { s1: { ...question, sessionId: "s1" } },
      planApprovals: { s1: { ...plan, sessionId: "s1" } },
    });
    sync("s1");
    expect(sidebarAndCard("w1")).toEqual({ sidebar: "plan", card: "plan" });
  });

  it("lets a question in one session outrank a plan in another on both", () => {
    useAppStore.setState({
      agentQuestions: { s2a: { ...question, sessionId: "s2a" } },
      planApprovals: { s2b: { ...plan, sessionId: "s2b" } },
    });
    sync("s2a");
    sync("s2b");
    expect(sidebarAndCard("w2")).toEqual({ sidebar: "needs-you", card: "needs-you" });
  });

  it("shows a sub-agent waiting for approval as needs-you on both", () => {
    useAppStore
      .getState()
      .updateSubagentControl(null, "s1", "child-tool", { tool_use_id: "child-tool", tool_name: "Bash", input: {} });
    expect(sidebarAndCard("w1")).toEqual({ sidebar: "needs-you", card: "needs-you" });
  });

  it("leaves a workspace with nothing pending without flags", () => {
    expect(sidebarAndCard("w1")).toEqual({ sidebar: null, card: "idle" });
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
      sleeping: 0,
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

describe("sleeping group", () => {
  it("starts the Sleeping status group folded and opens it on toggle", () => {
    expect(isGroupOpen("status", "sleeping", {})).toBe(false);
    expect(isGroupOpen("status", "sleeping", { "status:sleeping": true })).toBe(true);
  });

  it("leaves every other group open until folded", () => {
    expect(isGroupOpen("status", "idle", {})).toBe(true);
    expect(isGroupOpen("status", "idle", { "status:idle": true })).toBe(false);
    expect(isGroupOpen("project", "sleeping", {})).toBe(true);
  });

  it("reports whole days since the least recently used entry", () => {
    const now = Date.parse("2026-12-05T12:00:00Z");
    const entries = [
      entry("a", { status: "sleeping", lastUsed: "2026-11-04 08:00:00" }),
      entry("b", { status: "sleeping", lastUsed: "2026-12-05T09:00:00Z" }),
    ];
    expect(oldestAgeDays(entries, now)).toBe(31);
    expect(oldestAgeDays([entries[1]], now)).toBe(0);
    expect(oldestAgeDays([entry("c", { lastUsed: "" })], now)).toBeNull();
  });

  it("sorts sleeping cards and the Sleeping group last", () => {
    const groups = groupEntries(
      [entry("z", { status: "sleeping" }), entry("i", { status: "idle" }), entry("r", { status: "running" })],
      "status",
    );
    expect(groups.map((g) => g.key)).toEqual(["running", "idle", "sleeping"]);
  });
});
