// @vitest-environment happy-dom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it } from "vitest";
import { useSettingsLeaveGuard } from "../../hooks/useSettingsLeaveGuard";
import { useAppStore } from "../useAppStore";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const where = () => {
  const s = useAppStore.getState();
  return { workflows: s.workflowsOpen, settings: s.settingsOpen, section: s.settingsSection };
};

describe("workflows navigation", () => {
  beforeEach(() => {
    useAppStore.setState({ workflowsOpen: false, settingsOpen: false, settingsSection: null });
  });

  it("sends the old Settings section to the page, from either way in", () => {
    useAppStore.getState().openSettings("workflows");
    expect(where()).toEqual({ workflows: true, settings: false, section: null });

    useAppStore.getState().openSettings("general");
    useAppStore.getState().setSettingsSection("workflows");
    expect(where()).toEqual({ workflows: true, settings: false, section: null });
  });

  it("keeps no new-bot request when the open section turns the move down", async () => {
    let leave: (() => void) | null = null;
    const Guard = () => {
      useSettingsLeaveGuard((go) => {
        leave = go;
        return true;
      });
      return null;
    };
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(createElement(Guard)));
    useAppStore.setState({ workflowsOpen: true, settingsSection: "general", newBotRequest: null });

    useAppStore.getState().requestNewBot("implementer", true);
    // The question is on screen; nothing is asked of Bots yet.
    expect(where()).toEqual({ workflows: false, settings: true, section: "general" });
    expect(useAppStore.getState().newBotRequest).toBeNull();

    // Leaving after all carries the request along.
    act(() => leave!());
    expect(where().section).toBe("bots");
    expect(useAppStore.getState().newBotRequest).toEqual({ handle: "implementer", edits: true });
    await act(async () => root.unmount());
  });

  it.each([
    ["openSettings", () => useAppStore.getState().openSettings()],
    ["openScheduler", () => useAppStore.getState().openScheduler()],
    ["openDocuments", () => useAppStore.getState().openDocuments()],
    ["openClaudetteChat", () => useAppStore.getState().openClaudetteChat()],
    ["toggleClaudetteChat", () => useAppStore.getState().toggleClaudetteChat()],
    ["goToDashboard", () => useAppStore.getState().goToDashboard()],
    ["selectWorkspace", () => useAppStore.getState().selectWorkspace("w1")],
    ["selectRepository", () => useAppStore.getState().selectRepository("r1")],
  ])("is left by %s", (_name, leave) => {
    useAppStore.setState({ claudetteChatOpen: false, selectedWorkspaceId: null, selectedRepositoryId: null });
    useAppStore.getState().openWorkflows();
    leave();
    expect(useAppStore.getState().workflowsOpen).toBe(false);
  });
});
