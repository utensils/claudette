import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";
import { selectVisibleDocumentPane } from "./uiSlice";

describe("uiSlice.manualWorkspaceOrderByRepo", () => {
  beforeEach(() => {
    useAppStore.setState({ manualWorkspaceOrderByRepo: {} });
  });

  it("marks and clears a single repo manual workspace order", () => {
    useAppStore.getState().markWorkspaceOrderManual("repo-a");
    useAppStore.getState().markWorkspaceOrderManual("repo-b");

    useAppStore.getState().clearManualWorkspaceOrder("repo-a");

    expect(useAppStore.getState().manualWorkspaceOrderByRepo).toEqual({
      "repo-b": "manual",
    });
  });

  it("keeps existing state object when clearing a repo that is already automatic", () => {
    const stateBefore = useAppStore.getState();

    useAppStore.getState().clearManualWorkspaceOrder("repo-a");

    expect(useAppStore.getState()).toBe(stateBefore);
  });
});

describe("uiSlice.expandRepo", () => {
  beforeEach(() => {
    useAppStore.setState({ repoCollapsed: {} });
  });

  it("removes a collapsed repo from the map", () => {
    // expandRepo deletes the key entirely instead of writing `false`
    // because absence is the canonical "expanded" state. Keeps the map
    // small over time as repos churn.
    useAppStore.setState({ repoCollapsed: { "repo-a": true, "repo-b": true } });

    useAppStore.getState().expandRepo("repo-a");

    expect(useAppStore.getState().repoCollapsed).toEqual({ "repo-b": true });
  });

  it("is a no-op when the repo is already expanded", () => {
    const before = useAppStore.getState();

    useAppStore.getState().expandRepo("repo-not-collapsed");

    // Reference-equal: the slice short-circuits to keep subscribers calm.
    expect(useAppStore.getState()).toBe(before);
  });

  it("cleans up a stale `false` entry instead of leaving it in the map", () => {
    // Defensive: nothing in the codebase writes `false` to repoCollapsed
    // anymore (toggleRepoCollapsed deletes on toggle-back), but expandRepo
    // is the canonicalizer of last resort — if a stale entry ever sneaks
    // in, the next expand call must purge it so the "absence === expanded"
    // invariant holds for selectors that use `id in repoCollapsed`.
    useAppStore.setState({ repoCollapsed: { "repo-a": false, "repo-b": true } });

    useAppStore.getState().expandRepo("repo-a");

    expect(useAppStore.getState().repoCollapsed).toEqual({ "repo-b": true });
  });
});

describe("uiSlice.toggleRepoCollapsed", () => {
  beforeEach(() => {
    useAppStore.setState({ repoCollapsed: {} });
  });

  it("collapses an absent repo by writing `true`", () => {
    useAppStore.getState().toggleRepoCollapsed("repo-a");
    expect(useAppStore.getState().repoCollapsed).toEqual({ "repo-a": true });
  });

  it("expands a collapsed repo by deleting the key (not writing false)", () => {
    // The map's invariant is "absence === expanded". Writing `false` would
    // accumulate stale entries over time as repos churn through collapse
    // cycles. Deleting on toggle-back keeps it canonical at the source.
    useAppStore.setState({ repoCollapsed: { "repo-a": true, "repo-b": true } });

    useAppStore.getState().toggleRepoCollapsed("repo-a");

    expect(useAppStore.getState().repoCollapsed).toEqual({ "repo-b": true });
    expect("repo-a" in useAppStore.getState().repoCollapsed).toBe(false);
  });
});

describe("uiSlice documents library and pane", () => {
  beforeEach(() => {
    useAppStore.setState({
      documentsOpen: false,
      documentPane: null,
      settingsOpen: false,
      schedulerOpen: false,
      selectedWorkspaceId: null,
      selectedRepositoryId: null,
    });
  });

  it("opening the library closes Settings and the scheduler", () => {
    useAppStore.setState({ settingsOpen: true, schedulerOpen: true });

    useAppStore.getState().openDocuments();

    const s = useAppStore.getState();
    expect(s.documentsOpen).toBe(true);
    expect(s.settingsOpen).toBe(false);
    expect(s.schedulerOpen).toBe(false);
  });

  it("opening Schedules for a task remembers it until the page clears it", () => {
    useAppStore.setState({ settingsOpen: true, documentsOpen: true });
    useAppStore.getState().openSchedulerForTask("t1");
    const s = useAppStore.getState();
    expect(s.schedulerOpen).toBe(true);
    expect(s.settingsOpen).toBe(false);
    expect(s.documentsOpen).toBe(false);
    expect(s.schedulerFocusTaskId).toBe("t1");
    useAppStore.getState().clearSchedulerFocus();
    expect(useAppStore.getState().schedulerFocusTaskId).toBeNull();
  });

  it("opening Settings or the scheduler closes the library", () => {
    useAppStore.getState().openDocuments();
    useAppStore.getState().openSettings();
    expect(useAppStore.getState().documentsOpen).toBe(false);

    useAppStore.getState().openDocuments();
    useAppStore.getState().openScheduler();
    expect(useAppStore.getState().documentsOpen).toBe(false);
    expect(useAppStore.getState().schedulerOpen).toBe(true);
  });

  it("closeDocuments leaves everything else alone", () => {
    useAppStore.getState().openDocuments();
    useAppStore.getState().closeDocuments();
    expect(useAppStore.getState().documentsOpen).toBe(false);
  });

  it("navigating to a workspace, project or the dashboard leaves the library", () => {
    for (const leave of [
      () => useAppStore.getState().selectWorkspace("w1"),
      () => useAppStore.getState().selectRepository("r1"),
      () => {
        useAppStore.setState({ selectedWorkspaceId: "w1" });
        useAppStore.getState().goToDashboard();
      },
    ]) {
      useAppStore.getState().openDocuments();
      leave();
      expect(useAppStore.getState().documentsOpen).toBe(false);
    }
  });

  it("opens and closes the pane beside the chat", () => {
    useAppStore.getState().openDocumentPane("d1");
    expect(useAppStore.getState().documentPane).toEqual({
      documentId: "d1",
      version: null,
      compareTo: null,
    });

    useAppStore.getState().openDocumentPane("d1", 3, 2);
    expect(useAppStore.getState().documentPane).toEqual({
      documentId: "d1",
      version: 3,
      compareTo: 2,
    });

    useAppStore.getState().closeDocumentPane();
    expect(useAppStore.getState().documentPane).toBeNull();
  });

  it("shows the pane only in the workspace it was opened in, and again on return", () => {
    useAppStore.setState({ selectedWorkspaceId: "ws-a", documentPaneWorkspaceId: null });
    useAppStore.getState().openDocumentPane("d1", 2);
    expect(useAppStore.getState().documentPaneWorkspaceId).toBe("ws-a");
    expect(selectVisibleDocumentPane(useAppStore.getState())).toEqual({
      documentId: "d1",
      version: 2,
      compareTo: null,
    });

    useAppStore.getState().selectWorkspace("ws-b");
    expect(selectVisibleDocumentPane(useAppStore.getState())).toBeNull();

    useAppStore.getState().selectWorkspace("ws-a");
    expect(selectVisibleDocumentPane(useAppStore.getState())?.documentId).toBe("d1");

    // Opening a document in another workspace moves the one pane there.
    useAppStore.getState().selectWorkspace("ws-b");
    useAppStore.getState().openDocumentPane("d2");
    expect(selectVisibleDocumentPane(useAppStore.getState())?.documentId).toBe("d2");
    useAppStore.getState().selectWorkspace("ws-a");
    expect(selectVisibleDocumentPane(useAppStore.getState())).toBeNull();

    useAppStore.getState().closeDocumentPane();
    expect(useAppStore.getState().documentPaneWorkspaceId).toBeNull();
  });

  it("keeps the pane width as plain UI state", () => {
    useAppStore.getState().setDocumentPaneWidth(640);
    expect(useAppStore.getState().documentPaneWidth).toBe(640);
  });
});

describe("uiSlice.factoryExpanded", () => {
  beforeEach(() => {
    useAppStore.setState({ factoryExpanded: {}, repoCollapsed: { "repo-a": true } });
  });

  it("starts collapsed for every factory", () => {
    expect(useAppStore.getState().factoryExpanded).toEqual({});
  });

  it("toggles by deleting the key rather than writing false", () => {
    useAppStore.getState().toggleFactoryExpanded("f1");
    useAppStore.getState().toggleFactoryExpanded("f2");
    expect(useAppStore.getState().factoryExpanded).toEqual({ f1: true, f2: true });

    useAppStore.getState().toggleFactoryExpanded("f1");
    expect(useAppStore.getState().factoryExpanded).toEqual({ f2: true });
  });

  it("leaves the state object alone when expanding an already expanded factory", () => {
    useAppStore.getState().expandFactory("f1");
    const before = useAppStore.getState();
    useAppStore.getState().expandFactory("f1");
    expect(useAppStore.getState()).toBe(before);
  });

  it("is not touched by expandRepo, which new workspaces use", () => {
    useAppStore.getState().expandRepo("repo-a");
    expect(useAppStore.getState().repoCollapsed).toEqual({});
    expect(useAppStore.getState().factoryExpanded).toEqual({});
  });
});
