import { describe, expect, it } from "vitest";
import type { CompletedTurn, ToolActivity } from "../../stores/useAppStore";
import type { SubagentTaskRun } from "../../hooks/useTaskTracker";
import { agentPaneItemRunning, agentPaneItems, liveAgentGroup } from "./agentPaneModel";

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
