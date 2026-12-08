// @vitest-environment happy-dom

/**
 * A subagent that never reports progress (a quick background agent, or one
 * whose progress ticks are throttled away) only ever sends `task_started`
 * and then `task_notification`. Without a status from `task_started`, the
 * Agent activity read as "queued" for its whole run, and the agents header
 * and pane counted it as finished.
 */

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type HandlerRecord = (event: { payload: unknown }) => void;
const registeredHandlers = new Map<string, HandlerRecord[]>();

vi.mock("@tauri-apps/api/event", () => ({
  listen: (eventName: string, handler: HandlerRecord) => {
    const list = registeredHandlers.get(eventName) ?? [];
    list.push(handler);
    registeredHandlers.set(eventName, list);
    return Promise.resolve(() => {
      const after =
        registeredHandlers.get(eventName)?.filter((h) => h !== handler) ?? [];
      registeredHandlers.set(eventName, after);
    });
  },
}));

vi.mock("../services/tauri", async () => {
  const actual = await vi.importActual<typeof import("../services/tauri")>(
    "../services/tauri",
  );
  return {
    ...actual,
    loadChatHistory: vi.fn().mockResolvedValue([]),
    saveTurnToolActivities: vi.fn().mockResolvedValue(undefined),
    setSessionCliInvocation: vi.fn().mockResolvedValue(undefined),
    updateTurnToolActivityProgress: vi.fn().mockResolvedValue(undefined),
    updateTurnAgentActivity: vi.fn().mockResolvedValue(undefined),
  };
});

vi.mock("../services/tauri/subagentModel", () => ({
  resolveSubagentModel: vi.fn().mockResolvedValue(null),
}));

import { useAgentStream } from "./useAgentStream";
import { useAppStore, type ToolActivity } from "../stores/useAppStore";
import { findToolActivity } from "../stores/findToolActivity";

const WS_ID = "ws-1";
const SESSION_ID = "session-1";
const AGENT_ID = "toolu_agent1";

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function mountHook(): Promise<void> {
  function Probe() {
    useAgentStream();
    return null;
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<Probe />);
  });
}

async function fireStream(streamEvent: Record<string, unknown>): Promise<void> {
  await fireAgentEvent({ Stream: streamEvent });
}

async function fireAgentEvent(event: Record<string, unknown>): Promise<void> {
  const handlers = registeredHandlers.get("agent-stream") ?? [];
  expect(handlers.length).toBeGreaterThan(0);
  await act(async () => {
    for (const handler of handlers) {
      handler({
        payload: {
          workspace_id: WS_ID,
          chat_session_id: SESSION_ID,
          event,
        },
      });
    }
  });
}

function agentActivity(overrides: Partial<ToolActivity> = {}): ToolActivity {
  return {
    toolUseId: AGENT_ID,
    toolName: "Agent",
    inputJson: JSON.stringify({ description: "Scout", run_in_background: true }),
    resultText: "Async agent launched successfully.",
    collapsed: true,
    summary: "Scout",
    ...overrides,
  };
}

function statusOf(): string | null | undefined {
  return findToolActivity(useAppStore.getState(), SESSION_ID, AGENT_ID)?.agentStatus;
}

beforeEach(() => {
  registeredHandlers.clear();
  useAppStore.setState({
    toolActivities: {},
    completedTurns: {},
    streamingContent: {},
    streamingThinking: {},
    promptStartTime: {},
    sessionsByWorkspace: {},
    liveAgentTasks: {},
  });
});

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
});

describe("useAgentStream — task_started", () => {
  it("marks the agent running before any progress arrives", async () => {
    useAppStore.setState({ toolActivities: { [SESSION_ID]: [agentActivity()] } });
    await mountHook();

    await fireStream({ type: "system", subtype: "task_started", task_id: "a1", tool_use_id: AGENT_ID });

    expect(statusOf()).toBe("running");
  });

  it("keeps a status the event reports", async () => {
    useAppStore.setState({ toolActivities: { [SESSION_ID]: [agentActivity()] } });
    await mountHook();

    await fireStream({
      type: "system",
      subtype: "task_notification",
      task_id: "a1",
      tool_use_id: AGENT_ID,
      status: "completed",
    });

    expect(statusOf()).toBe("completed");
  });
});

describe("useAgentStream — live background agents", () => {
  const live = () => useAppStore.getState().liveAgentTasks[SESSION_ID] ?? [];
  const started = { type: "system", subtype: "task_started", task_id: "a1", tool_use_id: AGENT_ID };

  it("counts a background agent from its start until its notification", async () => {
    useAppStore.setState({ toolActivities: { [SESSION_ID]: [agentActivity()] } });
    await mountHook();

    await fireStream(started);
    expect(live()).toEqual([AGENT_ID]);

    await fireStream({ ...started, subtype: "task_notification", status: "completed" });
    expect(live()).toEqual([]);
  });

  it("ignores a foreground agent, which ends with its turn", async () => {
    useAppStore.setState({
      toolActivities: {
        [SESSION_ID]: [agentActivity({ inputJson: JSON.stringify({ description: "Scout" }) })],
      },
    });
    await mountHook();

    await fireStream(started);

    expect(live()).toEqual([]);
  });

  it("forgets every background agent when the CLI process exits", async () => {
    useAppStore.setState({ toolActivities: { [SESSION_ID]: [agentActivity()] } });
    await mountHook();
    await fireStream(started);

    await fireAgentEvent({ ProcessExited: 0 });

    expect(live()).toEqual([]);
  });
});
