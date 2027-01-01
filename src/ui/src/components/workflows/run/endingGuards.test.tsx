// @vitest-environment happy-dom
// Sleeping a workspace and closing a chat from the tab strip stop the
// workflows there, so both ask first and do nothing on "no".
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  confirmEndsWorkflowRuns: vi.fn(async () => false),
  sleepWorkspace: vi.fn(async () => undefined),
  wakeWorkspace: vi.fn(),
  archiveChatSession: vi.fn(async () => null),
  createChatSession: vi.fn(),
  listChatSessions: vi.fn(async () => []),
  applySelectedModel: vi.fn(),
}));

vi.mock("./confirmEndsRuns", () => mocks);
vi.mock("../../../services/tauri", async (original) => ({
  ...(await original<typeof import("../../../services/tauri")>()),
  ...mocks,
}));

import { useAppStore } from "../../../stores/useAppStore";
import { session, workspace, WS } from "../../chat/bots/fixtures";
import { useSessionTabActions } from "../../chat/useSessionTabActions";
import { useWorkspaceSleep } from "../../sidebar/useWorkspaceSleep";

async function hook<T>(use: () => T): Promise<T> {
  let value!: T;
  function Probe() {
    value = use();
    return null;
  }
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));
  return value;
}

describe("ending what a workflow runs in", () => {
  it("does not sleep the workspace", async () => {
    useAppStore.setState({ workspaces: [workspace()] });
    const { sleep } = await hook(useWorkspaceSleep);
    await act(async () => sleep(WS));
    expect(mocks.confirmEndsWorkflowRuns).toHaveBeenCalledWith({ kind: "sleep", workspace_id: WS });
    expect(mocks.sleepWorkspace).not.toHaveBeenCalled();
    expect(useAppStore.getState().workspaces[0].sleeping).toBeFalsy();

    // And a later yes still works: the first answer left nothing behind.
    mocks.confirmEndsWorkflowRuns.mockResolvedValueOnce(true);
    await act(async () => sleep(WS));
    expect(mocks.sleepWorkspace).toHaveBeenCalledWith(WS);
  });

  it("does not close the chat", async () => {
    // Never used, so nothing else asks about closing it.
    const chat = session("chat-1");
    const actions = await hook(() =>
      useSessionTabActions({
        workspaceId: WS,
        activeSessions: [chat, session("chat-2")],
        activeSessionById: new Map([[chat.id, chat]]),
        diffTabs: [],
        fileTabs: [],
        selectedSessionId: chat.id,
        switchToSession: () => {},
        requestCloseFileTabsBatch: () => false,
      }),
    );
    await act(async () => actions.handleArchive(chat));
    expect(mocks.confirmEndsWorkflowRuns).toHaveBeenCalledWith({
      kind: "close_chat",
      chat_session_id: "chat-1",
    });
    expect(mocks.archiveChatSession).not.toHaveBeenCalled();
  });
});
