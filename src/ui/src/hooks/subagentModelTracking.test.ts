import { describe, expect, it, vi } from "vitest";
import type { ToolActivity } from "../stores/useAppStore";
import type { StreamEvent } from "../types/agent-events";
import { SubagentModelTracker, type SubagentModelOps } from "./subagentModelTracking";

function setup(resolved: { model: string; source: "input" | "definition" | "parent" } | null) {
  const activities: Record<string, ToolActivity> = {
    agent: {
      toolUseId: "agent",
      toolName: "Agent",
      inputJson: JSON.stringify({ subagent_type: "Explore", model: "haiku" }),
      resultText: "",
      collapsed: true,
      summary: "",
    },
  };
  let resolve!: () => void;
  const answered = new Promise<void>((r) => (resolve = r));
  const ops: SubagentModelOps = {
    getActivity: (_s, id) => activities[id],
    update: (_s, id, updates) => {
      activities[id] = { ...activities[id], ...updates };
    },
    persist: vi.fn(),
    sessionModel: () => "sonnet",
    agentActivities: () => Object.values(activities),
    resolve: vi.fn(async () => {
      resolve();
      return resolved;
    }),
  };
  return { tracker: new SubagentModelTracker(ops), ops, activities, answered };
}

const started: StreamEvent = { type: "system", subtype: "task_started", tool_use_id: "agent" };
const subagentMessage = (model: string): StreamEvent => ({
  type: "assistant",
  parent_tool_use_id: "agent",
  message: { content: [], model },
});
const flush = () => new Promise((r) => setTimeout(r, 0));

describe("SubagentModelTracker", () => {
  it("asks the backend once with the input model, type and parent model", async () => {
    const { tracker, ops, activities } = setup({ model: "haiku", source: "input" });
    tracker.observe("s", { type: "assistant", message: { content: [], model: "claude-sonnet-5-5" } });
    tracker.observe("s", started);
    tracker.observe("s", started);
    await flush();
    expect(ops.resolve).toHaveBeenCalledTimes(1);
    expect(ops.resolve).toHaveBeenCalledWith({
      chatSessionId: "s",
      subagentType: "Explore",
      inputModel: "haiku",
      parentModel: "claude-sonnet-5-5",
    });
    expect(activities.agent.agentModel).toBe("haiku");
    expect(activities.agent.agentModelSource).toBe("input");
  });

  it("replaces the alias with the concrete id the subagent reports, keeping the source", async () => {
    const { tracker, activities, ops } = setup({ model: "haiku", source: "input" });
    tracker.observe("s", started);
    await flush();
    tracker.observe("s", subagentMessage("claude-haiku-5-5"), () => "2026-12-07T20:00:00Z");
    expect(activities.agent.agentModel).toBe("claude-haiku-5-5");
    expect(activities.agent.agentModelSource).toBe("input");
    expect(activities.agent.agentLastEventAt).toBe("2026-12-07T20:00:00Z");
    expect(ops.persist).toHaveBeenCalled();
  });

  it("applies the context window the turn result reports for the model", async () => {
    const { tracker, activities } = setup({ model: "haiku", source: "input" });
    tracker.observe("s", started);
    await flush();
    tracker.observe("s", subagentMessage("claude-haiku-5-5"));
    tracker.observe("s", {
      type: "result",
      subtype: "success",
      modelUsage: { "claude-haiku-5-5": { contextWindow: 200_000 } },
    });
    expect(activities.agent.agentContextWindow).toBe(200_000);
  });

  it("still attributes the observed model when the backend can't answer", async () => {
    const { tracker, activities, ops } = setup(null);
    (ops.resolve as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error("offline"));
    tracker.observe("s", { type: "assistant", message: { content: [], model: "claude-opus-5-5" } });
    tracker.observe("s", started);
    await flush();
    tracker.observe("s", subagentMessage("claude-opus-5-5"));
    expect(activities.agent.agentModel).toBe("claude-opus-5-5");
    expect(activities.agent.agentModelSource).toBe("parent");
  });

  it("refreshes lastEventAt on throttled stream_event heartbeats so streaming agents don't look quiet", () => {
    const { tracker, activities } = setup(null);
    const delta: StreamEvent = {
      type: "stream_event",
      parent_tool_use_id: "agent",
      event: { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "a" } },
    };
    tracker.observe("s", delta, () => "2026-12-07T20:00:00.000Z");
    expect(activities.agent.agentLastEventAt).toBe("2026-12-07T20:00:00.000Z");
    // Within 2s: throttled so token deltas don't churn the store.
    tracker.observe("s", delta, () => "2026-12-07T20:00:00.500Z");
    expect(activities.agent.agentLastEventAt).toBe("2026-12-07T20:00:00.000Z");
    // Past 2s: refreshes.
    tracker.observe("s", delta, () => "2026-12-07T20:00:03.000Z");
    expect(activities.agent.agentLastEventAt).toBe("2026-12-07T20:00:03.000Z");
  });

  it("resolves attribution if a subagent message arrives before task_started", async () => {
    const { tracker, ops, activities } = setup({ model: "haiku", source: "input" });
    tracker.observe("s", subagentMessage("claude-haiku-5-5"));
    await flush();
    expect(ops.resolve).toHaveBeenCalledTimes(1);
    expect(activities.agent.agentModel).toBe("claude-haiku-5-5");
    expect(activities.agent.agentModelSource).toBe("input");
  });
});
