import { beforeEach, describe, expect, it } from "vitest";
import { isOnGlobalDashboard } from "../navigation";
import { useAppStore } from "../useAppStore";
import { INITIAL_APP_CHAT_STATE } from "./appChatSlice";
import type { AppChatStateSnapshot } from "../../services/tauri/appChat";

describe("appChatSlice", () => {
  beforeEach(() => {
    useAppStore.setState({
      appChat: { ...INITIAL_APP_CHAT_STATE },
      claudetteChatOpen: false,
      claudetteChatDrawerOpen: false,
      settingsOpen: false,
      schedulerOpen: false,
      documentsOpen: false,
      selectedWorkspaceId: null,
      selectedRepositoryId: null,
    });
  });

  it("replaces snapshot via setAppChatSnapshot", () => {
    const next: AppChatStateSnapshot = {
      ...INITIAL_APP_CHAT_STATE,
      status: "running",
      streaming_text: "Hello",
      messages: [
        {
          id: "m1",
          role: "user",
          content: "Hi",
          thinking: null,
          tool_calls: [],
          created_at: "2026-12-30T00:00:00Z",
        },
      ],
    };

    useAppStore.getState().setAppChatSnapshot(next);

    expect(useAppStore.getState().appChat).toEqual(next);
  });

  it("ignores null or malformed snapshots in setAppChatSnapshot", () => {
    useAppStore
      .getState()
      .setAppChatSnapshot(null as unknown as AppChatStateSnapshot);

    expect(useAppStore.getState().appChat).toEqual(INITIAL_APP_CHAT_STATE);
  });

  it("appends text and thinking deltas incrementally", () => {
    useAppStore.getState().appendAppChatDelta("thinking", "Step 1");
    useAppStore.getState().appendAppChatDelta("thinking", " -> Step 2");
    useAppStore.getState().appendAppChatDelta("text", "Done");
    useAppStore.getState().appendAppChatDelta("text", "!");

    expect(useAppStore.getState().appChat.streaming_thinking).toBe("Step 1 -> Step 2");
    expect(useAppStore.getState().appChat.streaming_text).toBe("Done!");
  });

  it("ignores empty deltas without creating a new state object", () => {
    const before = useAppStore.getState();
    useAppStore.getState().appendAppChatDelta("text", "");
    expect(useAppStore.getState()).toBe(before);
  });

  it("resets local app chat state cleanly", () => {
    useAppStore.getState().setAppChatSnapshot({
      ...INITIAL_APP_CHAT_STATE,
      status: "running",
      streaming_text: "partial",
      error: "boom",
    });

    useAppStore.getState().resetAppChatLocal();

    expect(useAppStore.getState().appChat).toEqual(INITIAL_APP_CHAT_STATE);
  });
});

describe("claudetteChatOpen & claudetteChatDrawerOpen navigation exclusivity", () => {
  beforeEach(() => {
    useAppStore.setState({
      claudetteChatOpen: false,
      claudetteChatDrawerOpen: false,
      settingsOpen: false,
      schedulerOpen: false,
      documentsOpen: false,
      selectedWorkspaceId: null,
      selectedRepositoryId: null,
    });
  });

  it("opening top-level Claudette Chat closes other center views and the drawer", () => {
    useAppStore.setState({
      settingsOpen: true,
      schedulerOpen: true,
      documentsOpen: true,
      claudetteChatDrawerOpen: true,
    });

    useAppStore.getState().openClaudetteChat();

    const s = useAppStore.getState();
    expect(s.claudetteChatOpen).toBe(true);
    expect(s.claudetteChatDrawerOpen).toBe(false);
    expect(s.settingsOpen).toBe(false);
    expect(s.schedulerOpen).toBe(false);
    expect(s.documentsOpen).toBe(false);
    expect(isOnGlobalDashboard(s)).toBe(false);
  });

  it("opening the drawer closes top-level Claudette Chat without clearing workspace selection", () => {
    useAppStore.setState({
      selectedWorkspaceId: "ws-1",
      claudetteChatOpen: true,
    });

    useAppStore.getState().openClaudetteChatDrawer();

    const s = useAppStore.getState();
    expect(s.claudetteChatDrawerOpen).toBe(true);
    expect(s.claudetteChatOpen).toBe(false);
    expect(s.selectedWorkspaceId).toBe("ws-1");
  });

  it("toggleClaudetteChat and toggleClaudetteChatDrawer flip open/closed cleanly", () => {
    useAppStore.getState().toggleClaudetteChat();
    expect(useAppStore.getState().claudetteChatOpen).toBe(true);
    useAppStore.getState().toggleClaudetteChat();
    expect(useAppStore.getState().claudetteChatOpen).toBe(false);

    useAppStore.getState().toggleClaudetteChatDrawer();
    expect(useAppStore.getState().claudetteChatDrawerOpen).toBe(true);
    useAppStore.getState().toggleClaudetteChatDrawer();
    expect(useAppStore.getState().claudetteChatDrawerOpen).toBe(false);
  });

  it("other navigation actions close top-level Claudette Chat", () => {
    const actions: Array<() => void> = [
      () => useAppStore.getState().openSettings(),
      () => useAppStore.getState().openScheduler(),
      () => useAppStore.getState().openDocuments(),
      () => useAppStore.getState().selectWorkspace("ws-1"),
      () => useAppStore.getState().selectRepository("repo-1"),
      () => useAppStore.getState().goToDashboard(),
    ];

    for (const action of actions) {
      useAppStore.getState().openClaudetteChat();
      expect(useAppStore.getState().claudetteChatOpen).toBe(true);
      action();
      expect(useAppStore.getState().claudetteChatOpen).toBe(false);
    }
  });
});
