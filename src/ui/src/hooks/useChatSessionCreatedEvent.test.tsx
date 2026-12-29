// @vitest-environment happy-dom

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
      const after = registeredHandlers.get(eventName)?.filter((h) => h !== handler) ?? [];
      registeredHandlers.set(eventName, after);
    });
  },
}));

const setSelectedChatSessionMock = vi.fn().mockResolvedValue(undefined);
vi.mock("../services/tauri", () => ({
  setSelectedChatSession: (...args: unknown[]) => setSelectedChatSessionMock(...args),
}));

import { useChatSessionCreatedEvent } from "./useChatSessionCreatedEvent";
import { useAppStore } from "../stores/useAppStore";
import type { ChatSession } from "../types";

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function mountHook(): Promise<void> {
  function Probe() {
    useChatSessionCreatedEvent();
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

function makeSession(id: string): ChatSession {
  return {
    id,
    workspace_id: "ws-1",
    session_id: null,
    name: "Team / worker",
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: new Date().toISOString(),
    archived_at: null,
    cli_invocation: null,
    agent_status: "Stopped",
    needs_attention: false,
    attention_kind: null,
  };
}

beforeEach(() => {
  registeredHandlers.clear();
  setSelectedChatSessionMock.mockClear();
  useAppStore.setState({
    selectedWorkspaceId: null,
    selectedSessionIdByWorkspaceId: {},
    sessionsByWorkspace: {},
    sessionsLoadedByWorkspace: {},
    chatMessages: {},
    completedTurns: {},
    toolActivities: {},
    chatAttachments: {},
    streamingContent: {},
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

describe("useChatSessionCreatedEvent", () => {
  it("registers a Tauri listener for chat-session-created", async () => {
    await mountHook();
    expect(registeredHandlers.get("chat-session-created")?.length).toBeGreaterThan(0);
  });

  it("adds the created session to the store", async () => {
    await mountHook();
    const handlers = registeredHandlers.get("chat-session-created") ?? [];
    const session = makeSession("session-1");

    await act(async () => {
      for (const handler of handlers) {
        handler({ payload: session });
      }
    });

    expect(useAppStore.getState().sessionsByWorkspace["ws-1"]).toEqual([session]);
    expect(useAppStore.getState().sessionsLoadedByWorkspace["ws-1"]).toBe(true);
  });

  it("removes archived sessions and evicts their chat memory on chat-session-archived", async () => {
    const keep = makeSession("session-keep");
    const closed = makeSession("session-closed");
    useAppStore.setState({
      sessionsByWorkspace: { "ws-1": [keep, closed] },
      selectedSessionIdByWorkspaceId: { "ws-1": keep.id },
      chatMessages: {
        [keep.id]: [
          {
            id: "m-keep",
            workspace_id: "ws-1",
            chat_session_id: keep.id,
            role: "Assistant",
            content: "still open",
            cost_usd: null,
            duration_ms: null,
            created_at: "",
            thinking: null,
            input_tokens: null,
            output_tokens: null,
            cache_read_tokens: null,
            cache_creation_tokens: null,
          },
        ],
        [closed.id]: [
          {
            id: "m-closed",
            workspace_id: "ws-1",
            chat_session_id: closed.id,
            role: "Assistant",
            content: "review transcript",
            cost_usd: null,
            duration_ms: null,
            created_at: "",
            thinking: null,
            input_tokens: null,
            output_tokens: null,
            cache_read_tokens: null,
            cache_creation_tokens: null,
          },
        ],
      },
      completedTurns: {
        [closed.id]: [
          {
            id: "t-1",
            activities: [],
            messageCount: 1,
            collapsed: true,
            afterMessageIndex: 0,
          },
        ],
      },
      toolActivities: { [closed.id]: [] },
      streamingContent: { [closed.id]: "partial" },
    });

    await mountHook();
    const handlers = registeredHandlers.get("chat-session-archived") ?? [];
    expect(handlers.length).toBeGreaterThan(0);

    await act(async () => {
      for (const handler of handlers) {
        handler({ payload: { id: closed.id, workspace_id: "ws-1" } });
      }
    });

    const state = useAppStore.getState();
    expect(state.sessionsByWorkspace["ws-1"]).toEqual([keep]);
    expect(state.chatMessages[closed.id]).toBeUndefined();
    expect(state.completedTurns[closed.id]).toBeUndefined();
    expect(state.toolActivities[closed.id]).toBeUndefined();
    expect(state.streamingContent[closed.id]).toBeUndefined();
    expect(state.chatMessages[keep.id]).toHaveLength(1);
  });

  it("syncs the focused chat session id to the backend", async () => {
    await mountHook();
    expect(setSelectedChatSessionMock).toHaveBeenLastCalledWith(null);

    await act(async () => {
      useAppStore.setState({
        selectedWorkspaceId: "ws-1",
        selectedSessionIdByWorkspaceId: { "ws-1": "session-1" },
      });
    });

    expect(setSelectedChatSessionMock).toHaveBeenLastCalledWith("session-1");
  });
});
