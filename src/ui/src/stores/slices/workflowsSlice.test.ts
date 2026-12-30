import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";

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
