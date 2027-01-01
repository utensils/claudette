// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const stopAgentBackgroundTask = vi.fn((_session: string, _task: string) => Promise.resolve());
vi.mock("../../services/tauri/pty", () => ({
  stopAgentBackgroundTask: (session: string, task: string) =>
    stopAgentBackgroundTask(session, task),
}));

vi.mock("../../workers/highlight.worker?worker", () => ({
  default: class FakeWorker {
    postMessage(): void {}
    addEventListener(): void {}
    terminate(): void {}
  },
}));

import "../../i18n";
import {
  useAppStore,
  type AgentToolCall,
  type CompletedTurn,
  type ToolActivity,
} from "../../stores/useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import styles from "./ChatPanel.module.css";
import rowStyles from "./SubagentRow.module.css";
import { AgentRollupGroup, MAX_GROUP_GLYPHS } from "./AgentActivityGroups";
import { AGENT_VISIBLE_CALLS, AgentToolCallGroup } from "./AgentToolCallGroup";
import { ToolActivitiesSection } from "./ToolActivitiesSection";
import { activityMatchesSearch } from "./agentToolCallRendering";
import { TurnSummary } from "./TurnSummary";

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

function agent(id: string, overrides: Partial<ToolActivity> = {}): ToolActivity {
  return {
    toolUseId: id,
    toolName: "Agent",
    inputJson: JSON.stringify({ description: id, subagent_type: "Explore" }),
    resultText: "",
    collapsed: true,
    summary: id,
    ...overrides,
  };
}

function call(i: number): AgentToolCall {
  return {
    toolUseId: `call-${i}`,
    toolName: "Read",
    agentId: "a",
    input: { file_path: `/repo/file-${i}.ts` },
    status: "completed",
    startedAt: "2026-10-30T00:00:00Z",
  };
}

async function render(node: React.ReactNode): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(node);
  });
  return container;
}

beforeEach(() => {
  useAppStore.setState({ collapsedToolGroupsBySession: {} });
});

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => root.unmount());
  }
  for (const container of mountedContainers.splice(0)) container.remove();
});

describe("AgentToolCallGroup", () => {
  it("leads with the description and shows type, state icon, and usage", async () => {
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", {
          agentStatus: "completed",
          agentToolUseCount: 38,
          agentTotalTokens: 84_669,
          agentDurationMs: 180_027,
        })}
        searchQuery=""
      />,
    );
    expect(container.querySelector(`.${rowStyles.rowTitle}`)?.textContent).toBe("a1");
    expect(container.querySelector(`.${rowStyles.rowType}`)?.textContent).toBe("Explore");
    expect(container.querySelector('[role="img"]')?.getAttribute("data-state")).toBe("done");
    const stats = container.querySelector(`.${rowStyles.rowStats}`)?.textContent ?? "";
    expect(stats).toContain("38 calls");
    expect(stats).toContain("85k");
    expect(stats).toContain("3m 0s");
    // The tool name is no longer a label on the row.
    expect(container.querySelector(`.${rowStyles.agentRowHeader}`)?.textContent).not.toContain(
      "Agent",
    );
  });

  it("shows only the latest calls until expanded", async () => {
    const calls = Array.from({ length: AGENT_VISIBLE_CALLS + 5 }, (_, i) => call(i));
    const container = await render(
      <AgentToolCallGroup activity={agent("a1", { agentToolCalls: calls })} searchQuery="" />,
    );
    const rows = () => container.querySelectorAll(`.${styles.agentToolCall}`).length;
    expect(rows()).toBe(AGENT_VISIBLE_CALLS);
    // Oldest calls are the ones hidden.
    expect(container.textContent).not.toContain("file-0.ts");
    expect(container.textContent).toContain(`file-${AGENT_VISIBLE_CALLS + 4}.ts`);

    const showAll = [...container.querySelectorAll("button")].find((b) =>
      b.textContent?.includes(`Show all ${calls.length}`),
    ) as HTMLButtonElement;
    await act(async () => showAll.click());
    expect(rows()).toBe(calls.length);
  });

  it("reveals hidden calls when a search query is active", async () => {
    const calls = Array.from({ length: AGENT_VISIBLE_CALLS + 2 }, (_, i) => call(i));
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", { agentToolCalls: calls })}
        searchQuery="file-0"
      />,
    );
    expect(container.querySelectorAll(`.${styles.agentToolCall}`).length).toBe(
      calls.length,
    );
  });
});

describe("AgentRollupGroup", () => {
  it("summarizes member agents by state and total tokens", async () => {
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[
          agent("a1", { agentStatus: "running", agentTotalTokens: 1000 }),
          agent("a2", { agentStatus: "completed", agentTotalTokens: 2500 }),
          agent("a3", { agentStatus: "failed" }),
        ]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    const counts = container.querySelector(`.${rowStyles.groupCounts}`)?.textContent;
    expect(container.textContent).toContain("3 agents");
    expect(counts).toBe("1 running · 1 done · 1 failed");
    expect(container.querySelector(`.${rowStyles.groupStats}`)?.textContent).toContain(
      "3.5k tokens",
    );
    // One status glyph per agent in the header.
    expect(
      container.querySelectorAll(`.${rowStyles.groupGlyphs} [role="img"]`).length,
    ).toBe(3);
    expect(container.querySelectorAll(`.${rowStyles.agentRow}`).length).toBe(3);
  });

  it("hides member agents when collapsed", async () => {
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[agent("a1"), agent("a2")]}
        collapsed
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    expect(container.querySelectorAll(`.${rowStyles.agentRow}`).length).toBe(0);
  });

  it("is used for consecutive live Agent calls in grouped mode", async () => {
    const container = await render(
      <ToolActivitiesSection
        sessionId="s"
        toolDisplayMode="grouped"
        searchQuery=""
        activities={[agent("a1"), agent("a2")]}
      />,
    );
    expect(container.textContent).toContain("2 agents");
    // Expanded by default; each member starts individually collapsed.
    expect(container.querySelectorAll(`.${rowStyles.agentRow}`).length).toBe(2);
    expect(container.querySelectorAll(`.${styles.agentNestedChat}`).length).toBe(0);
  });

  it("renders the same rollup for a completed turn", async () => {
    const activities = [agent("a1"), agent("a2")];
    const turn: CompletedTurn = {
      id: "t",
      activities,
      messageCount: 1,
      collapsed: true,
      afterMessageIndex: 1,
    };
    const container = await render(
      <TurnSummary
        turn={turn}
        activities={activities}
        kind="agents"
        sessionId="s"
        label="2 agents"
        collapsed={false}
        onToggle={() => {}}
        assistantText=""
        searchQuery=""
      />,
    );
    expect(container.querySelector(`.${rowStyles.groupCounts}`)).toBeTruthy();
    expect(container.querySelectorAll(`.${rowStyles.agentRow}`).length).toBe(2);
  });
});

describe("subagent rows", () => {
  it("shows a solid chip for a chosen model and a dashed one for an inherited model", async () => {
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[
          agent("chosen", { agentModel: "claude-haiku-5-5", agentModelSource: "input" }),
          agent("inherited", { agentModel: "claude-opus-5-5", agentModelSource: "parent" }),
        ]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    const chips = [...container.querySelectorAll(`.${rowStyles.modelChip}`)];
    expect(chips.map((c) => c.textContent)).toEqual(["Haiku 5.5", "Opus 5.5"]);
    expect(chips[0].classList.contains(rowStyles.modelChipInherited)).toBe(false);
    expect(chips[1].classList.contains(rowStyles.modelChipInherited)).toBe(true);
    expect(chips[0].getAttribute("title")).toContain("Set by the Agent call's model");
    expect(chips[1].getAttribute("title")).toContain("Inherited from the parent session");
  });

  it("shows no chip when no model is known", async () => {
    const container = await render(
      <AgentToolCallGroup activity={agent("a1")} searchQuery="" />,
    );
    expect(container.querySelector(`.${rowStyles.modelChip}`)).toBeNull();
  });

  it("shows the latest action as tool and target while running", async () => {
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", {
          agentStatus: "running",
          agentToolCalls: [
            {
              ...call(1),
              toolName: "Read",
              input: { file_path: "/repo/src/agent/session.rs", offset: 214 },
              status: "running",
            },
          ],
        })}
        worktreePath="/repo"
        searchQuery=""
      />,
    );
    expect(container.querySelector(`.${rowStyles.rowAction}`)?.textContent).toBe(
      "Read · src/agent/session.rs:214",
    );
  });

  it("shows the first line of the result once finished", async () => {
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", {
          agentStatus: "completed",
          agentResultText: "Found 4 entry points; one setup sheet fits all.\n\nDetails…",
        })}
        searchQuery=""
      />,
    );
    expect(container.querySelector(`.${rowStyles.rowAction}`)).toBeNull();
    expect(container.querySelector(`.${rowStyles.rowResult}`)?.textContent).toBe(
      "Found 4 entry points; one setup sheet fits all.",
    );
  });

  it("also shows the first line of a failed agent's result", async () => {
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", {
          agentStatus: "failed",
          agentResultText: "Tool call denied by policy.\nMore details",
        })}
        searchQuery=""
      />,
    );
    expect(container.querySelector(`.${rowStyles.rowResult}`)?.textContent).toBe(
      "Tool call denied by policy.",
    );
  });

  it("shows model, why, cumulative tokens, and context window without a fill bar", async () => {
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", {
          agentStatus: "completed",
          agentModel: "claude-sonnet-5-5",
          agentModelSource: "definition",
          agentTotalTokens: 450_000,
          agentContextWindow: 200_000,
        })}
        searchQuery=""
      />,
    );
    const facts = container.querySelector(`.${rowStyles.facts}`)?.textContent ?? "";
    expect(facts).toContain("Set by the Explore agent definition");
    expect(facts).toContain("Total tokens");
    expect(facts).toContain("450k");
    expect(facts).toContain("Context window");
    expect(facts).toContain("200k");
    expect(container.querySelector('[role="meter"]')).toBeNull();
  });

  it("omits the context window fact when the window is unknown", async () => {
    const container = await render(
      <AgentToolCallGroup
        activity={agent("a1", { agentModel: "gpt-5.5", agentTotalTokens: 1000 })}
        searchQuery=""
      />,
    );
    const facts = container.querySelector(`.${rowStyles.facts}`)?.textContent ?? "";
    expect(facts).toContain("Total tokens");
    expect(facts).not.toContain("Context window");
  });

  it("offers a Stop button on a single running background agent row", async () => {
    stopAgentBackgroundTask.mockClear();
    const container = await render(
      <AgentToolCallGroup
        sessionId="s"
        activity={agent("solo", { agentStatus: "running", agentTaskId: "t-solo" })}
        collapsed={true}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    const stop = container.querySelector('button[aria-label="Stop solo"]') as HTMLButtonElement;
    expect(stop).toBeTruthy();
    await act(async () => stop.click());
    expect(stopAgentBackgroundTask).toHaveBeenCalledWith("s", "t-solo");
  });

  it("caps group header glyphs at MAX_GROUP_GLYPHS and shows a +N overflow badge", async () => {
    const many = Array.from({ length: MAX_GROUP_GLYPHS + 3 }, (_, i) =>
      agent(`a${i}`, { agentStatus: i < 2 ? "running" : "completed" }),
    );
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={many}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    expect(
      container.querySelectorAll(`.${rowStyles.groupGlyphs} [role="img"]`).length,
    ).toBe(MAX_GROUP_GLYPHS);
    expect(container.querySelector(`.${rowStyles.groupOverflow}`)?.textContent).toBe("+3");
  });

  it("matches subagent model names and types in chat search and highlights the chip", async () => {
    const act1 = agent("a1", {
      agentModel: "claude-haiku-5-5",
      agentModelSource: "input",
    });
    expect(activityMatchesSearch(act1, "haiku")).toBe(true);
    expect(activityMatchesSearch(act1, "explore")).toBe(true);
    expect(activityMatchesSearch(act1, "unrelated")).toBe(false);

    const container = await render(
      <AgentToolCallGroup activity={act1} searchQuery="haiku" />,
    );
    const mark = container.querySelector(`.${rowStyles.modelChip} mark`);
    expect(mark?.textContent).toBe("Haiku");
  });

  it("stops every running agent through the background-task stop path", async () => {
    stopAgentBackgroundTask.mockClear();
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[
          agent("a1", { agentStatus: "running", agentTaskId: "t1" }),
          agent("a2", { agentStatus: "running", agentTaskId: "t2" }),
          agent("a3", { agentStatus: "completed", agentTaskId: "t3" }),
        ]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    const stop = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Stop all",
    ) as HTMLButtonElement;
    await act(async () => stop.click());
    expect(stopAgentBackgroundTask.mock.calls).toEqual([
      ["s", "t1"],
      ["s", "t2"],
    ]);
  });

  it("tells the user when an agent could not be stopped", async () => {
    stopAgentBackgroundTask.mockClear();
    stopAgentBackgroundTask.mockImplementationOnce(() =>
      Promise.reject(new Error("Agent session is not running")),
    );
    useAppStore.setState({ toasts: [] });
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[
          agent("a1", { agentStatus: "running", agentTaskId: "t1" }),
          agent("a2", { agentStatus: "running", agentTaskId: "t2" }),
        ]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    const stop = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Stop all",
    ) as HTMLButtonElement;
    await act(async () => stop.click());
    expect(useAppStore.getState().toasts.map((toast) => toast.message)).toEqual([
      "Couldn't stop 1 agent: Error: Agent session is not running",
    ]);
  });

  it.each(["a1", null])("reopens a checkpointed Claude worker with launch ID %s until its next completion", async (launchId) => {
    const resumed = {
      session_id: "s", run_id: "t1", linked_session_id: null, harness: "claude",
      parent_run_id: null, assignment: null, status: "running", summary: null,
      tool_use_id: launchId, resume_tool_use_id: "send", report_kind: null, report_summary: null,
      updated_at: "2026-12-31T20:00:00Z", revision: 2,
    };
    useAppStore.setState({ subagentRuns: { [subagentSessionKey(null, "s")]: [resumed] } });
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[agent("a1", { agentStatus: "completed", agentTaskId: "t1", agentResultText: "old answer" })]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    expect(container.textContent).toContain("1 running");
    expect(container.textContent).toContain("Stop all");
    expect(container.textContent).not.toContain("old answer");
    await act(async () => useAppStore.getState().mergeSubagentRuns(null, [
      { ...resumed, revision: 3, status: "completed", summary: "new answer" },
    ]));
    expect(container.textContent).toContain("1 done");
    expect(container.textContent).not.toContain("Stop all");
    useAppStore.setState({ subagentRuns: {} });
  });

  it("treats an agent the host marked disconnected as stopped", async () => {
    useAppStore.setState({
      workspaces: [{
        id: "w", repository_id: "r", name: "w", branch_name: "b", worktree_path: null,
        status: "Active", agent_status: "Idle", status_line: "", created_at: "",
        sort_order: 0, input_values: null, remote_connection_id: null,
      }],
      selectedWorkspaceId: "w",
      selectedSessionIdByWorkspaceId: { w: "s" },
      subagentRuns: {
        [subagentSessionKey(null, "s")]: [{
          session_id: "s", run_id: "t1", linked_session_id: null, harness: "claude",
          parent_run_id: null, assignment: null, status: "disconnected", summary: null,
          tool_use_id: "a1", report_kind: null, report_summary: null, updated_at: "", revision: 1,
        }],
      },
    });
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[agent("a1", { agentStatus: "running", agentTaskId: "t1" })]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    expect(
      [...container.querySelectorAll("button")].some((b) => b.textContent === "Stop all"),
    ).toBe(false);
    expect(container.textContent).toContain("1 stopped");
    useAppStore.setState({ subagentRuns: {}, workspaces: [], selectedWorkspaceId: null });
  });

  it("hides Stop all when nothing is running", async () => {
    const container = await render(
      <AgentRollupGroup
        sessionId="s"
        activities={[agent("a1", { agentStatus: "completed", agentTaskId: "t1" })]}
        collapsed={false}
        onToggle={() => {}}
        searchQuery=""
      />,
    );
    expect(
      [...container.querySelectorAll("button")].some((b) => b.textContent === "Stop all"),
    ).toBe(false);
  });
});
