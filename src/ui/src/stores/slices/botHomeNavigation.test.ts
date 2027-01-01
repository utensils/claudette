// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it } from "vitest";
import { useSettingsLeaveGuard } from "../../hooks/useSettingsLeaveGuard";
import { isOnGlobalDashboard } from "../navigation";
import { useAppStore } from "../useAppStore";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const state = useAppStore.getState;

describe("Bot Home navigation", () => {
  beforeEach(() => {
    useAppStore.setState(useAppStore.getInitialState());
  });

  it.each([
    ["settings", () => state().openSettings()],
    ["scheduled", () => state().openScheduler()],
    ["documents", () => state().openDocuments()],
    ["workflows", () => state().openWorkflows()],
    ["Claudette Chat", () => state().openClaudetteChat()],
    ["Claudette Chat toggle", () => state().toggleClaudetteChat()],
    ["new bot", () => state().requestNewBot("builder", true)],
  ])("is mutually exclusive with %s", (_name, navigate) => {
    navigate();
    state().openBotHome();
    expect(state()).toMatchObject({
      botHomeOpen: true,
      settingsOpen: false,
      schedulerOpen: false,
      documentsOpen: false,
      workflowsOpen: false,
      claudetteChatOpen: false,
    });
    navigate();
    expect(state().botHomeOpen).toBe(false);
  });

  it("returns to Dashboard even without a previous workspace or project", () => {
    state().openBotHome();
    expect(isOnGlobalDashboard(state())).toBe(false);
    state().goToDashboard();
    expect(isOnGlobalDashboard(state())).toBe(true);
  });

  it("can jump back to the same workspace or project", () => {
    useAppStore.setState({ selectedWorkspaceId: "w1" });
    state().openBotHome();
    state().selectWorkspace("w1");
    expect(state()).toMatchObject({ botHomeOpen: false, selectedWorkspaceId: "w1" });
    state().selectRepository("r1");
    state().openBotHome();
    state().selectRepository("r1");
    expect(state()).toMatchObject({ botHomeOpen: false, selectedRepositoryId: "r1" });
  });

  it("waits for an open settings editor to allow navigation", async () => {
    let leave: (() => void) | null = null;
    function Guard() {
      useSettingsLeaveGuard((go) => {
        leave = go;
        return true;
      });
      return null;
    }
    state().openSettings("bots");
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(createElement(Guard)));
    try {
      state().openBotHome();
      expect(state()).toMatchObject({ settingsOpen: true, botHomeOpen: false });
      act(() => leave!());
      expect(state()).toMatchObject({ settingsOpen: false, botHomeOpen: true });
    } finally {
      await act(async () => root.unmount());
    }
  });
});
