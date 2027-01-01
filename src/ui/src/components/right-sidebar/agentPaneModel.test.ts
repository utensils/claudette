import { describe, expect, it } from "vitest";
import type { CompletedTurn, ToolActivity } from "../../stores/useAppStore";
import type { SubagentTaskRun } from "../../hooks/useTaskTracker";
import type { SubagentRow } from "../chat/subagentRowModel";
import {
  agentPaneAction,
  agentPaneEffectiveActivity,
  agentPaneItemRunning,
  agentPaneItems,
  agentPaneTotals,
  liveAgentGroup,
  runStatusByToolUse,
} from "./agentPaneModel";

function agent(toolUseId: string, overrides: Partial<ToolActivity> = {}): ToolActivity {
  return {
    toolUseId,
    toolName: "Agent",
    inputJson: JSON.stringify({ description: `Agent ${toolUseId}` }),
    resultText: "",
    collapsed: true,
    summary: "",
    ...overrides,
  };
}

function tool(toolUseId: string): ToolActivity {
  return { ...agent(toolUseId), toolName: "Read" };
}

function turn(id: string, activities: ToolActivity[]): CompletedTurn {
  return { id, activities, messageCount: 1, collapsed: true, afterMessageIndex: 0 };
}

function run(id: string, overrides: Partial<SubagentTaskRun> = {}): SubagentTaskRun {
  return { id, label: id, tasks: [], completedCount: 0, totalCount: 0, ...overrides };
}

describe("liveAgentGroup", () => {
  it("takes the live lane's agents, finished siblings included", () => {
    const live = [
      agent("a", { agentStatus: "running" }),
      agent("b", { agentStatus: "completed" }),
      tool("r"),
    ];
    const group = liveAgentGroup(live, []);
    expect(group.live).toBe(true);
    expect(group.activities.map((a) => a.toolUseId)).toEqual(["a", "b"]);
  });

  it("falls back to the newest completed turn with a running background agent", () => {
    const turns = [
      turn("t1", [agent("old", { agentStatus: "running" })]),
      turn("t2", [agent("x", { agentStatus: "running" }), agent("y", { agentStatus: "completed" })]),
      turn("t3", [agent("done", { agentStatus: "completed" })]),
    ];
    const group = liveAgentGroup([], turns);
    expect(group.live).toBe(false);
    expect(group.activities.map((a) => a.toolUseId)).toEqual(["x", "y"]);
  });

  it("is empty once every agent has finished", () => {
    const turns = [turn("t1", [agent("a", { agentStatus: "completed" })])];
    expect(liveAgentGroup([agent("b", { agentResultText: "ok" })], turns).activities).toEqual([]);
  });
});

describe("agentPaneItems", () => {
  it("joins activities to runs by tool use id and keeps unmatched native runs", () => {
    const runs = [
      run("toolu-a", { agent: { status: "running", toolUseId: "a" } }),
      run("codex-1", { agent: { status: "running", model: "gpt-5.5" } }),
    ];
    const items = agentPaneItems([agent("a"), agent("b")], runs);
    expect(items.map((i) => [i.key, i.activity?.toolUseId ?? null, i.run?.id ?? null])).toEqual([
      ["a", "a", "toolu-a"],
      ["b", "b", null],
      ["codex-1", null, "codex-1"],
    ]);
  });

  it("matches a run whose id is the tool use id", () => {
    const items = agentPaneItems([agent("a")], [run("a")]);
    expect(items).toHaveLength(1);
    expect(items[0].run?.id).toBe("a");
  });
});

describe("agentPaneItemRunning", () => {
  it("follows the activity state, and treats needs approval as live", () => {
    expect(agentPaneItemRunning({ key: "a", activity: agent("a", { agentStatus: "running" }), run: null }, false)).toBe(true);
    expect(agentPaneItemRunning({ key: "a", activity: agent("a", { agentStatus: "completed" }), run: null }, true)).toBe(false);
    expect(
      agentPaneItemRunning(
        { key: "a", activity: agent("a", { agentResultText: "ok" }), run: run("a", { agent: { status: "needs_approval" } }) },
        false,
      ),
    ).toBe(true);
  });

  it("reads a native run's status when there is no activity", () => {
    expect(agentPaneItemRunning({ key: "c", activity: null, run: run("c", { agent: { status: "running" } }) }, false)).toBe(true);
    expect(agentPaneItemRunning({ key: "c", activity: null, run: run("c", { agent: { status: "completed" } }) }, false)).toBe(false);
  });
});

describe("agentPaneAction", () => {
  const row = (overrides: Partial<SubagentRow>): SubagentRow => ({
    progressText: null,
    latest: null,
    resultLine: null,
    ...overrides,
  }) as SubagentRow;
  const withSummary = run("a", { agent: { status: "running", summary: "Reading environment.rs" } });

  it("prefers the run's newest summary while running", () => {
    expect(agentPaneAction(row({ progressText: "Reading mod.rs" }), withSummary, true)).toBe("Reading environment.rs");
  });

  it("falls back to progress text, then the latest tool call", () => {
    expect(agentPaneAction(row({ progressText: "Reading mod.rs" }), null, true)).toBe("Reading mod.rs");
    expect(agentPaneAction(row({ latest: { tool: "Read", target: "src/a.rs:4" } }), null, true)).toBe("Read · src/a.rs:4");
  });

  it("shows the result's first line once done", () => {
    expect(agentPaneAction(row({ resultLine: "Found 3 tables" }), withSummary, false)).toBe("Found 3 tables");
  });

  it("uses the summary for a native run with no chat row", () => {
    expect(agentPaneAction(null, withSummary, true)).toBe("Reading environment.rs");
    expect(agentPaneAction(null, null, true)).toBeNull();
  });
});

describe("an agent orphaned by an app restart", () => {
  const orphan = agent("o", { agentStatus: "running" });
  const disconnected = run("o", { agent: { status: "disconnected", toolUseId: "o" } });

  it("is not running once its run is disconnected", () => {
    expect(agentPaneItemRunning({ key: "o", activity: orphan, run: disconnected }, false)).toBe(false);
  });

  it("does not keep its turn in the pane", () => {
    const turns = [turn("t1", [orphan])];
    expect(liveAgentGroup([], turns, runStatusByToolUse([disconnected])).activities).toEqual([]);
    expect(liveAgentGroup([], turns).activities).toHaveLength(1);
  });

  it("still counts a run that is live or waiting on approval", () => {
    const waiting = run("o", { agent: { status: "needs_approval", toolUseId: "o" } });
    expect(agentPaneItemRunning({ key: "o", activity: agent("o", { agentStatus: "completed" }), run: waiting }, false)).toBe(true);
    const live = run("o", { agent: { status: "running", toolUseId: "o" } });
    expect(agentPaneItemRunning({ key: "o", activity: orphan, run: live }, false)).toBe(true);
  });
});

describe("the pane's run statuses", () => {
  it("lets an archived disconnected run end its activity", () => {
    const orphan = agent("o", { agentStatus: "running" });
    const statuses = runStatusByToolUse([
      { id: "history-1", agent: { status: "disconnected", toolUseId: "o" } },
    ]);
    expect(agentPaneItemRunning({ key: "o", activity: orphan, run: null }, false, statuses)).toBe(false);
    expect(liveAgentGroup([], [turn("t", [orphan])], statuses).activities).toEqual([]);
    expect(
      agentPaneEffectiveActivity({ key: "o", activity: orphan, run: null }, statuses)?.agentStatus,
    ).toBe("stopped");
  });

  it("counts failed and stopped agents separately from done in pane totals", () => {
    const items = [
      { key: "r", activity: agent("r", { agentStatus: "running", agentTotalTokens: 100 }), run: null },
      { key: "d", activity: agent("d", { agentStatus: "completed", agentTotalTokens: 200 }), run: null },
      { key: "f", activity: agent("f", { agentStatus: "failed", agentTotalTokens: 50 }), run: null },
      { key: "s", activity: agent("s", { agentStatus: "running" }), run: null },
    ];
    const statuses = runStatusByToolUse([
      { id: "h", agent: { status: "disconnected", toolUseId: "s" } },
    ]);
    expect(agentPaneTotals(items, false, statuses)).toEqual({
      running: 1,
      done: 1,
      failed: 1,
      stopped: 1,
      tokens: 350,
    });
  });
});

it("counts a resumed worker once and hides its old answer while it works", () => {
  const done = agent("a", { agentStatus: "completed", agentResultText: "last attempt" });
  const runs = [run("worker", { agent: { status: "running", toolUseId: "a", resumed: true } })];
  const statuses = runStatusByToolUse(runs);
  const group = liveAgentGroup([], [turn("first", [done])], statuses);
  const items = agentPaneItems(group.activities, runs);
  expect(items).toHaveLength(1);
  expect(agentPaneTotals(items, group.live, statuses).running).toBe(1);
  expect(agentPaneEffectiveActivity(items[0], statuses)).toMatchObject({ agentStatus: "running", agentResultText: null });
  expect(done.agentResultText).toBe("last attempt");
});
