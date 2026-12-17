import { beforeEach, describe, expect, it, vi } from "vitest";

const { getAppSettingMock, notifyMock } = vi.hoisted(() => ({
  getAppSettingMock: vi.fn<(key: string) => Promise<string | null>>(async () => null),
  notifyMock: vi.fn<(id: string | null) => Promise<void>>(async () => {}),
}));
vi.mock("../services/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../services/tauri")>()),
  getAppSetting: (key: string) => getAppSettingMock(key),
  notifyWorkspaceSelected: (id: string | null) => notifyMock(id),
}));

import {
  applyPersistedViewState,
  buildPersistedViewState,
  createViewStatePersistenceController,
  hydratePersistedViewState,
  parsePersistedViewState,
  type PersistedViewStateV1,
} from "./useViewTogglePersistence";
import { fileBufferKey } from "../stores/slices/fileTreeSlice";
import { useAppStore } from "../stores/useAppStore";
import type { Workspace } from "../types";

function makeWorkspace(
  id: string,
  status: Workspace["status"] = "Active",
  repositoryId = "repo-1",
): Workspace {
  return {
    id,
    repository_id: repositoryId,
    name: `workspace-${id}`,
    branch_name: "main",
    worktree_path: `/tmp/${id}`,
    status,
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

function makePersistedState(
  overrides: Partial<PersistedViewStateV1> = {},
): PersistedViewStateV1 {
  return {
    version: 1,
    sidebarVisible: true,
    rightSidebarVisible: false,
    terminalPanelVisible: false,
    sidebarWidth: 260,
    rightSidebarWidth: 250,
    terminalHeight: 300,
    composerHeight: 52,
    rightSidebarTab: "files",
    sidebarGroupBy: "project",
    sidebarSortBy: "manual",
    sidebarRepoFilter: "all",
    sidebarShowArchived: false,
    sidebarShowTurnCount: false,
    sidebarShowPrTag: true,
    sidebarShowBranch: true,
    sidebarHideSleeping: false,
    sidebarHideBaseBranch: false,
    selectedWorkspaceId: null,
    selectedSessionIdByWorkspaceId: {},
    repoCollapsed: {},
    statusGroupCollapsed: {},
    allFilesExpandedDirsByWorkspace: {},
    allFilesSelectedPathByWorkspace: {},
    fileTabsByWorkspace: {},
    activeFileTabByWorkspace: {},
    diffTabsByWorkspace: {},
    diffSelectionByWorkspace: {},
    tabOrderByWorkspace: {},
    activeTerminalTabId: {},
    revealedTerminalTabIds: {},
    terminalPaneTrees: {},
    activeTerminalPaneId: {},
    ...overrides,
  };
}

function resetStore() {
  useAppStore.setState({
    selectedWorkspaceId: null,
    selectedSessionIdByWorkspaceId: {},
    sidebarVisible: true,
    rightSidebarVisible: false,
    terminalViewByWorkspace: {},
    sidebarWidth: 260,
    rightSidebarWidth: 250,
    terminalHeight: 300,
    composerHeight: 52,
    rightSidebarTabByWorkspace: {},
    sidebarGroupBy: "project",
    sidebarSortBy: "manual",
    sidebarRepoFilter: "all",
    sidebarShowArchived: false,
    sidebarShowTurnCount: false,
    sidebarShowPrTag: true,
    sidebarShowBranch: true,
    sidebarHideSleeping: false,
    sidebarHideBaseBranch: false,
    repoCollapsed: {},
    statusGroupCollapsed: {},
    allFilesExpandedDirsByWorkspace: {},
    allFilesSelectedPathByWorkspace: {},
    fileTabsByWorkspace: {},
    activeFileTabByWorkspace: {},
    fileBuffers: {},
    diffTabsByWorkspace: {},
    diffSelectionByWorkspace: {},
    diffSelectedFile: null,
    diffSelectedLayer: null,
    diffContent: null,
    diffError: null,
    tabOrderByWorkspace: {},
    activeTerminalTabId: {},
    terminalPaneTrees: {},
    activeTerminalPaneId: {},
  });
}

describe("view state persistence", () => {
  beforeEach(resetStore);

  it("reads the previous release's sidebar view state", () => {
    // What the previous release wrote: group by "status" / "repo", a single
    // repo id (or "all"), and none of the new view-menu fields.
    const legacy = (overrides: Record<string, unknown>) =>
      JSON.stringify({ version: 1, sidebarRepoFilter: "all", ...overrides });

    const status = parsePersistedViewState(
      legacy({ sidebarGroupBy: "status", sidebarRepoFilter: "repo-a" }),
    )!;
    expect(status.sidebarGroupBy).toBe("pr");
    expect(status.sidebarRepoFilter).toEqual(["repo-a"]);

    const repo = parsePersistedViewState(legacy({ sidebarGroupBy: "repo" }))!;
    expect(repo.sidebarGroupBy).toBe("project");
    expect(repo.sidebarRepoFilter).toBe("all");
    expect(repo.sidebarSortBy).toBe("manual");
    expect(repo.sidebarShowPrTag).toBe(true);
    expect(repo.sidebarShowBranch).toBe(true);
    expect(repo.sidebarHideBaseBranch).toBe(false);
  });

  it("reads the pre-view-state group-by key's old values as their new names", async () => {
    const legacy: Record<string, string> = { "view:sidebar_group_by": "status" };
    getAppSettingMock.mockImplementation(async (key) => legacy[key] ?? null);
    await hydratePersistedViewState([]);
    expect(useAppStore.getState().sidebarGroupBy).toBe("pr");

    legacy["view:sidebar_group_by"] = "repo";
    useAppStore.setState({ sidebarGroupBy: "none" });
    await hydratePersistedViewState([]);
    expect(useAppStore.getState().sidebarGroupBy).toBe("project");
    getAppSettingMock.mockReset();
    getAppSettingMock.mockImplementation(async () => null);
  });

  it("round-trips the new sidebar view fields", () => {
    useAppStore.setState({
      sidebarGroupBy: "agent",
      sidebarSortBy: "recent",
      sidebarRepoFilter: ["repo-a", "repo-b"],
      sidebarShowPrTag: false,
      sidebarShowBranch: false,
      sidebarHideBaseBranch: true,
    });
    const parsed = parsePersistedViewState(
      JSON.stringify(buildPersistedViewState(useAppStore.getState())),
    )!;
    expect(parsed).toMatchObject({
      sidebarGroupBy: "agent",
      sidebarSortBy: "recent",
      sidebarRepoFilter: ["repo-a", "repo-b"],
      sidebarShowPrTag: false,
      sidebarShowBranch: false,
      sidebarHideBaseBranch: true,
    });
  });

  it("serializes UI state without unsaved file buffers or live PTY fields", () => {
    const key = fileBufferKey("ws-a", "src/main.ts");
    useAppStore.setState({
      selectedWorkspaceId: "ws-a",
      fileTabsByWorkspace: { "ws-a": ["src/main.ts"] },
      activeFileTabByWorkspace: { "ws-a": "src/main.ts" },
      fileBuffers: {
        [key]: {
          baseline: "saved",
          buffer: "unsaved edit",
          isBinary: false,
          isSymlink: false,
          sizeBytes: 5,
          truncated: false,
          imageBytesB64: null,
          loaded: true,
          loadError: null,
          preview: "source",
          editorViewState: null,
          externallyChanged: false,
        },
      },
      terminalPaneTrees: {
        9: { kind: "leaf", id: "leaf-1", ptyId: 44, spawnError: "boom" },
      },
      activeTerminalPaneId: { 9: "leaf-1" },
    });

    const persisted = buildPersistedViewState(useAppStore.getState());
    expect(JSON.stringify(persisted)).not.toContain("unsaved edit");
    expect(persisted.terminalPaneTrees[9]).toEqual({
      kind: "leaf",
      id: "leaf-1",
    });
  });

  it("hydrates valid workspace tabs and reloads file tabs as unloaded buffers", () => {
    applyPersistedViewState(
      makePersistedState({
        selectedWorkspaceId: "ws-a",
        selectedSessionIdByWorkspaceId: { "ws-a": "session-2" },
        rightSidebarVisible: true,
        terminalPanelVisible: true,
        fileTabsByWorkspace: { "ws-a": ["src/main.ts"] },
        activeFileTabByWorkspace: { "ws-a": "src/main.ts" },
        diffTabsByWorkspace: {
          "ws-a": [{ path: "src/main.ts", layer: "unstaged" }],
        },
        diffSelectionByWorkspace: {
          "ws-a": { path: "src/main.ts", layer: "unstaged" },
        },
        tabOrderByWorkspace: {
          "ws-a": [
            { kind: "session", sessionId: "session-2" },
            { kind: "terminal", terminalTabId: 7 },
            { kind: "file", path: "src/main.ts" },
          ],
        },
        activeTerminalTabId: { "ws-a": 7 },
        revealedTerminalTabIds: { "ws-a": [7] },
        terminalPaneTrees: {
          7: {
            kind: "split",
            id: "split-1",
            direction: "horizontal",
            children: [
              { kind: "leaf", id: "leaf-1" },
              { kind: "leaf", id: "leaf-2" },
            ],
            sizes: [35, 65],
          },
        },
        activeTerminalPaneId: { 7: "leaf-2" },
      }),
      [makeWorkspace("ws-a")],
    );

    const state = useAppStore.getState();
    expect(state.selectedWorkspaceId).toBe("ws-a");
    expect(state.selectedSessionIdByWorkspaceId["ws-a"]).toBe("session-2");
    expect(state.activeFileTabByWorkspace["ws-a"]).toBe("src/main.ts");
    expect(state.diffSelectedFile).toBeNull();
    expect(state.fileBuffers[fileBufferKey("ws-a", "src/main.ts")]).toMatchObject({
      loaded: false,
      baseline: "",
      buffer: "",
    });
    expect(state.activeTerminalTabId["ws-a"]).toBe(7);
    expect(state.activeTerminalPaneId[7]).toBe("leaf-2");
    // Terminal tabs the user opened come back in the strip after a restart.
    expect(state.revealedTerminalTabIds).toEqual({ "ws-a": [7] });
    // Terminal tabs load after view state, so their place in the strip is
    // kept rather than filtered against an empty tab list.
    expect(state.tabOrderByWorkspace["ws-a"]).toEqual([
      { kind: "session", sessionId: "session-2" },
      { kind: "terminal", terminalTabId: 7 },
      { kind: "file", path: "src/main.ts" },
    ]);
  });

  // State written before terminals moved into the strip has no opened-tab
  // list: its auto-created "Terminal 1" rows must not appear in every
  // workspace's strip.
  it("reads a missing opened-terminal list as none opened", () => {
    const parsed = parsePersistedViewState(JSON.stringify({ version: 1 }))!;
    expect(parsed.revealedTerminalTabIds).toEqual({});
    const withIds = parsePersistedViewState(
      JSON.stringify({ version: 1, revealedTerminalTabIds: { "ws-a": [4, "x", -1, 5] } }),
    )!;
    expect(withIds.revealedTerminalTabIds).toEqual({ "ws-a": [4, 5] });
  });

  it("parses terminal entries in the saved tab order and drops malformed ones", () => {
    const parsed = parsePersistedViewState(
      JSON.stringify({
        version: 1,
        tabOrderByWorkspace: {
          "ws-a": [
            { kind: "terminal", terminalTabId: 3 },
            { kind: "terminal", terminalTabId: "3" },
            { kind: "terminal" },
          ],
        },
      }),
    )!;
    expect(parsed.tabOrderByWorkspace["ws-a"]).toEqual([
      { kind: "terminal", terminalTabId: 3 },
    ]);
  });

  it("drops stale workspace-scoped state and falls back to the dashboard", () => {
    applyPersistedViewState(
      makePersistedState({
        selectedWorkspaceId: "missing",
        selectedSessionIdByWorkspaceId: {
          missing: "session-missing",
          archived: "session-archived",
        },
        fileTabsByWorkspace: {
          missing: ["dead.ts"],
          archived: ["archived.ts"],
        },
        activeFileTabByWorkspace: {
          missing: "dead.ts",
          archived: "archived.ts",
        },
        activeTerminalTabId: {
          missing: 1,
          archived: 2,
        },
      }),
      [makeWorkspace("live"), makeWorkspace("archived", "Archived")],
    );

    const state = useAppStore.getState();
    expect(state.selectedWorkspaceId).toBeNull();
    expect(state.selectedSessionIdByWorkspaceId).toEqual({});
    expect(state.fileTabsByWorkspace).toEqual({});
    expect(state.activeFileTabByWorkspace).toEqual({});
    expect(state.activeTerminalTabId).toEqual({});
  });

  it("keeps repo filters only when the repository still has active workspaces", () => {
    applyPersistedViewState(
      makePersistedState({
        sidebarRepoFilter: ["repo-live"],
      }),
      [makeWorkspace("live", "Active", "repo-live")],
    );
    expect(useAppStore.getState().sidebarRepoFilter).toEqual(["repo-live"]);

    applyPersistedViewState(
      makePersistedState({
        sidebarRepoFilter: ["repo-archived"],
      }),
      [makeWorkspace("archived", "Archived", "repo-archived")],
    );
    expect(useAppStore.getState().sidebarRepoFilter).toBe("all");
  });

  it("drops dead projects from a multi-project filter", () => {
    applyPersistedViewState(
      makePersistedState({ sidebarRepoFilter: ["repo-live", "repo-gone"] }),
      [makeWorkspace("live", "Active", "repo-live")],
    );
    expect(useAppStore.getState().sidebarRepoFilter).toEqual(["repo-live"]);
  });

  it("keeps collapsed agent groups across a restart", () => {
    applyPersistedViewState(
      makePersistedState({ statusGroupCollapsed: { "agent:idle": true, "agent:bogus": true } }),
      [],
    );
    expect(useAppStore.getState().statusGroupCollapsed).toEqual({ "agent:idle": true });
  });

  it("drops stale collapsed repo and status group state", () => {
    applyPersistedViewState(
      makePersistedState({
        repoCollapsed: {
          "repo-live": true,
          "repo-archived": true,
          "repo-stale": true,
        },
        statusGroupCollapsed: {
          "status:merged": true,
          "status:archived": false,
          "status:unknown": true,
        },
      }),
      [
        makeWorkspace("live", "Active", "repo-live"),
        makeWorkspace("archived", "Archived", "repo-archived"),
      ],
    );

    const state = useAppStore.getState();
    expect(state.repoCollapsed).toEqual({ "repo-live": true });
    expect(state.statusGroupCollapsed).toEqual({
      "status:merged": true,
      "status:archived": false,
    });
  });

  it("does not resurrect a stale diff selection when current view is chat", () => {
    useAppStore.setState({
      selectedWorkspaceId: "ws-a",
      diffTabsByWorkspace: {
        "ws-a": [{ path: "src/main.ts", layer: "unstaged" }],
      },
      diffSelectionByWorkspace: {
        "ws-a": { path: "src/main.ts", layer: "unstaged" },
      },
      diffSelectedFile: null,
      diffSelectedLayer: null,
    });

    const persisted = buildPersistedViewState(useAppStore.getState());
    expect(persisted.diffSelectionByWorkspace["ws-a"]).toBeUndefined();
  });

  it("does not postpone pending writes when unrelated state changes keep arriving", () => {
    let currentJson = "initial";
    const writes: string[] = [];
    const timers: Array<() => void> = [];
    const cleared: number[] = [];
    const controller = createViewStatePersistenceController({
      readJson: () => currentJson,
      writeJson: (json) => writes.push(json),
      setTimer: (callback) => {
        timers.push(callback);
        return timers.length - 1;
      },
      clearTimer: (id) => {
        cleared.push(id);
      },
    });

    controller.schedule();
    currentJson = "after-first-change";
    controller.schedule();
    currentJson = "after-streaming-noise";
    controller.schedule();

    expect(timers).toHaveLength(1);
    expect(cleared).toEqual([]);

    timers[0]();
    expect(writes).toEqual(["after-streaming-noise"]);
  });

  it("flushes a pending write during cleanup", () => {
    let currentJson = "before-close";
    const writes: string[] = [];
    const timers: Array<() => void> = [];
    const cleared: number[] = [];
    const controller = createViewStatePersistenceController({
      readJson: () => currentJson,
      writeJson: (json) => writes.push(json),
      setTimer: (callback) => {
        timers.push(callback);
        return timers.length - 1;
      },
      clearTimer: (id) => {
        cleared.push(id);
      },
    });

    controller.schedule();
    currentJson = "latest-before-close";
    controller.dispose();

    expect(cleared).toEqual([0]);
    expect(writes).toEqual(["latest-before-close"]);
  });
});

describe("hydratePersistedViewState selection notify", () => {
  const key = "view:state";

  it("tells the backend which workspace was restored", async () => {
    const state = buildPersistedViewState(useAppStore.getState());
    getAppSettingMock.mockImplementation(async (k) =>
      k === key ? JSON.stringify({ ...state, selectedWorkspaceId: "ws-r" }) : null,
    );
    notifyMock.mockClear();
    await hydratePersistedViewState([makeWorkspace("ws-r")]);
    expect(useAppStore.getState().selectedWorkspaceId).toBe("ws-r");
    expect(notifyMock).toHaveBeenCalledWith("ws-r");
    getAppSettingMock.mockReset();
    getAppSettingMock.mockImplementation(async () => null);
  });

  async function hydrateWith(selectedWorkspaceId: string | null, workspaces: Workspace[]) {
    const state = buildPersistedViewState(useAppStore.getState());
    getAppSettingMock.mockImplementation(async (k) =>
      k === key ? JSON.stringify({ ...state, selectedWorkspaceId }) : null,
    );
    useAppStore.setState({ selectedWorkspaceId: null });
    notifyMock.mockClear();
    await hydratePersistedViewState(workspaces);
    getAppSettingMock.mockReset();
    getAppSettingMock.mockImplementation(async () => null);
  }

  it("does not notify for a persisted selection whose workspace is gone", async () => {
    await hydrateWith("ws-deleted", [makeWorkspace("ws-other")]);
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(notifyMock).not.toHaveBeenCalled();
  });

  it("does not notify for a persisted selection that is archived", async () => {
    await hydrateWith("ws-old", [makeWorkspace("ws-old", "Archived")]);
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(notifyMock).not.toHaveBeenCalled();
  });

  it("does not notify when the persisted state has no selection", async () => {
    await hydrateWith(null, [makeWorkspace("ws-a")]);
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(notifyMock).not.toHaveBeenCalled();
  });

  it("does not notify when there is no persisted state at all", async () => {
    notifyMock.mockClear();
    useAppStore.setState({ selectedWorkspaceId: null });
    await hydratePersistedViewState([makeWorkspace("ws-a")]);
    expect(notifyMock).not.toHaveBeenCalled();
  });
});
