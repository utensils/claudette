import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatSession } from "../../types";

const getChatSessionMock = vi.fn();
const restoreChatSessionMock = vi.fn();
const listChatSessionsMock = vi.fn();

vi.mock("../../services/tauri/chatSessions", () => ({
  getChatSession: (...args: unknown[]) => getChatSessionMock(...args),
  restoreChatSession: (...args: unknown[]) => restoreChatSessionMock(...args),
  listChatSessions: (...args: unknown[]) => listChatSessionsMock(...args),
}));

import { useAppStore } from "../../stores/useAppStore";
import { restoreSessionIfArchived } from "./restoreSessionIfArchived";

function makeSession(
  id: string,
  status: ChatSession["status"],
  workspaceId = "ws-1",
): ChatSession {
  return {
    id,
    workspace_id: workspaceId,
    session_id: null,
    name: "Review · opus",
    name_edited: false,
    turn_count: 1,
    sort_order: 0,
    status,
    created_at: "2026-01-01T00:00:00Z",
    archived_at: status === "Archived" ? "2026-01-01T00:05:00Z" : null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
  };
}

beforeEach(() => {
  getChatSessionMock.mockReset();
  restoreChatSessionMock.mockReset();
  listChatSessionsMock.mockReset();
  useAppStore.setState({
    selectedWorkspaceId: "ws-1",
    sessionsByWorkspace: {},
    selectedSessionIdByWorkspaceId: {},
  });
});

describe("restoreSessionIfArchived", () => {
  it("skips IPC when the session is already active in the store", async () => {
    const active = makeSession("s-active", "Active");
    useAppStore.setState({ sessionsByWorkspace: { "ws-1": [active] } });

    await restoreSessionIfArchived("ws-1", "s-active");

    expect(getChatSessionMock).not.toHaveBeenCalled();
    expect(restoreChatSessionMock).not.toHaveBeenCalled();
  });

  it("restores an archived session, refreshes tabs, and selects it", async () => {
    const archived = makeSession("s-rev", "Archived");
    const restored = makeSession("s-rev", "Active");
    const impl = makeSession("s-impl", "Active");
    getChatSessionMock.mockResolvedValue(archived);
    restoreChatSessionMock.mockResolvedValue(restored);
    listChatSessionsMock.mockResolvedValue([impl, restored]);

    await restoreSessionIfArchived("ws-1", "s-rev");

    expect(restoreChatSessionMock).toHaveBeenCalledWith("s-rev");
    const state = useAppStore.getState();
    expect(state.sessionsByWorkspace["ws-1"]).toEqual([impl, restored]);
    expect(state.selectedSessionIdByWorkspaceId["ws-1"]).toBe("s-rev");
  });

  it("does not override selection if the user switched workspaces during restore", async () => {
    const archived = makeSession("s-rev", "Archived");
    const restored = makeSession("s-rev", "Active");
    getChatSessionMock.mockResolvedValue(archived);
    restoreChatSessionMock.mockImplementation(async () => {
      useAppStore.setState({ selectedWorkspaceId: "ws-other" });
      return restored;
    });
    listChatSessionsMock.mockResolvedValue([restored]);

    await restoreSessionIfArchived("ws-1", "s-rev");

    expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-other");
    expect(useAppStore.getState().sessionsByWorkspace["ws-1"]).toEqual([restored]);
  });
});
