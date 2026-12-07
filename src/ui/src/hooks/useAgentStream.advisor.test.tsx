// @vitest-environment happy-dom

/**
 * Advisor consultations reach the transcript through `useAgentStream`.
 *
 * The advisor is a server tool: the CLI streams a `server_tool_use` block
 * named `advisor`, then an `advisor_tool_result` block in the same
 * assistant message. Neither is a client `tool_use` / `tool_result`, so the
 * hook has to open and complete the activity itself.
 *
 * Harness matches `useAgentStream.workflowPersistence.test.tsx`: mock
 * `listen()` to capture the `agent-stream` handler, mount the hook, and
 * push raw stream payloads through it.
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
  };
});

import { useAgentStream } from "./useAgentStream";
import { useAppStore } from "../stores/useAppStore";
import { parseAdvisorOutcome } from "./advisorStream";

const WS_ID = "ws-1";
const SESSION_ID = "session-1";
const ADVISOR_ID = "srvtoolu_01";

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
  const handlers = registeredHandlers.get("agent-stream") ?? [];
  expect(handlers.length).toBeGreaterThan(0);
  await act(async () => {
    for (const handler of handlers) {
      handler({
        payload: {
          workspace_id: WS_ID,
          chat_session_id: SESSION_ID,
          event: { Stream: streamEvent },
        },
      });
    }
  });
}

function blockStart(index: number, contentBlock: Record<string, unknown>) {
  return {
    type: "stream_event",
    event: { type: "content_block_start", index, content_block: contentBlock },
  };
}

const serverToolUse = { type: "server_tool_use", id: ADVISOR_ID, name: "advisor" };
const advisorResult = {
  type: "advisor_tool_result",
  tool_use_id: ADVISOR_ID,
  content: { type: "advisor_redacted_result" },
};

function advisorActivities() {
  return (useAppStore.getState().toolActivities[SESSION_ID] ?? []).filter(
    (a) => a.toolName === "advisor",
  );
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

describe("useAgentStream — advisor consultations", () => {
  it("opens a consulting activity and completes it from the result block", async () => {
    await mountHook();

    await fireStream(blockStart(1, { ...serverToolUse, input: {} }));
    expect(advisorActivities()).toHaveLength(1);
    expect(advisorActivities()[0].toolUseId).toBe(ADVISOR_ID);
    expect(parseAdvisorOutcome(advisorActivities()[0].resultText).state).toBe(
      "consulting",
    );

    await fireStream(blockStart(2, advisorResult));
    expect(parseAdvisorOutcome(advisorActivities()[0].resultText)).toEqual({
      state: "consulted",
      advice: null,
    });

    // The full assistant message repeats both blocks; nothing changes.
    await fireStream({
      type: "assistant",
      message: { content: [serverToolUse, advisorResult] },
    });
    expect(advisorActivities()).toHaveLength(1);
  });

  it("records the consultation from the assistant message alone", async () => {
    await mountHook();

    await fireStream({
      type: "assistant",
      message: { content: [serverToolUse, advisorResult] },
    });

    expect(advisorActivities()).toHaveLength(1);
    expect(parseAdvisorOutcome(advisorActivities()[0].resultText).state).toBe(
      "consulted",
    );
  });
});
