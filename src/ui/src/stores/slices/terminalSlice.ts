import type { StateCreator } from "zustand";
import type {
  TerminalTab,
  TerminalPaneNode,
  TerminalPaneNodeId,
  TerminalSplitDirection,
} from "../../types";
import {
  allLeafIds as allPaneLeafIds,
  closeLeaf as closeLeafInTree,
  countLeaves as countPaneLeaves,
  makeLeaf as makePaneLeaf,
  splitLeaf as splitLeafInTree,
  updateSizes as updateSizesInTree,
} from "../terminalPaneTree";
import type { AppState } from "../useAppStore";
import { stripTerminalTabs } from "../../components/terminal/terminalStripTabs";

function orderTerminalTabs(tabs: TerminalTab[]): TerminalTab[] {
  return [...tabs].sort((a, b) => {
    const bySortOrder = a.sort_order - b.sort_order;
    if (bySortOrder !== 0) return bySortOrder;
    return a.id - b.id;
  });
}

/** Clear what would win over the terminal view in the main pane: the
 *  workspace's active file tab and, when it is the selected workspace, the
 *  diff selection (AppLayout's precedence is file > diff > terminal > chat). */
function releaseOtherSelections(s: AppState, wsId: string): Partial<AppState> {
  const patch: Partial<AppState> = {};
  if (s.activeFileTabByWorkspace[wsId] != null) {
    patch.activeFileTabByWorkspace = { ...s.activeFileTabByWorkspace, [wsId]: null };
  }
  if (s.selectedWorkspaceId === wsId && s.diffSelectedFile !== null) {
    patch.diffSelectedFile = null;
    patch.diffSelectedLayer = null;
    patch.diffPreviewMode = "diff";
    patch.diffPreviewContent = null;
    patch.diffPreviewLoading = false;
    patch.diffPreviewError = null;
  }
  return patch;
}

/** The state change that makes `tabId` the workspace's main pane. */
function terminalSelectionPatch(
  s: AppState,
  wsId: string,
  tabId: number,
): Partial<AppState> {
  const revealed = s.revealedTerminalTabIds[wsId] ?? [];
  return {
    ...releaseOtherSelections(s, wsId),
    activeTerminalTabId: { ...s.activeTerminalTabId, [wsId]: tabId },
    terminalViewByWorkspace: { ...s.terminalViewByWorkspace, [wsId]: true },
    revealedTerminalTabIds: revealed.includes(tabId)
      ? s.revealedTerminalTabIds
      : { ...s.revealedTerminalTabIds, [wsId]: [...revealed, tabId] },
  };
}

/**
 * After `goneTabId` leaves the strip (closed, or a Claudette terminal hidden
 * again): if it was the active tab, activate the strip tab to its left (or
 * the new first one); if the strip is now empty, fall back to the chat.
 * Only strip tabs count, so a hidden Claudette terminal never becomes the
 * terminal view's tab, and closing the last shell never leaves an empty
 * terminal view behind.
 */
function stripFallbackPatch(
  s: AppState,
  wsId: string,
  tabsBefore: readonly TerminalTab[],
  tabsAfter: readonly TerminalTab[],
  revealedAfter: readonly number[] | undefined,
  goneTabId: number,
): Partial<AppState> {
  const enabled = s.claudetteTerminalEnabled;
  const stripBefore = stripTerminalTabs(tabsBefore, s.revealedTerminalTabIds[wsId], enabled);
  const stripAfter = stripTerminalTabs(tabsAfter, revealedAfter, enabled);
  const patch: Partial<AppState> = {};
  if (s.activeTerminalTabId[wsId] === goneTabId) {
    const idx = stripBefore.findIndex((t) => t.id === goneTabId);
    const next = (idx > 0 ? stripAfter[idx - 1] : stripAfter[0]) ?? null;
    patch.activeTerminalTabId = { ...s.activeTerminalTabId, [wsId]: next?.id ?? null };
  }
  if (stripAfter.length === 0 && s.terminalViewByWorkspace[wsId]) {
    patch.terminalViewByWorkspace = { ...s.terminalViewByWorkspace, [wsId]: false };
  }
  return patch;
}

/** Selector: is the selected workspace showing its terminal view? */
export function selectTerminalViewActive(s: AppState): boolean {
  return s.selectedWorkspaceId
    ? s.terminalViewByWorkspace[s.selectedWorkspaceId] === true
    : false;
}

/** Patch that leaves the terminal view for one workspace, for the chat,
 *  diff and file selection actions in other slices. */
export function leaveTerminalViewPatch(
  s: AppState,
  wsId: string | null,
): Partial<AppState> {
  if (!wsId || !s.terminalViewByWorkspace[wsId]) return {};
  return { terminalViewByWorkspace: { ...s.terminalViewByWorkspace, [wsId]: false } };
}

export interface TerminalSlice {
  terminalTabs: Record<string, TerminalTab[]>;
  agentBackgroundTasksBySessionId: Record<string, TerminalTab[]>;
  pendingTerminalCommands: Array<{
    id: string;
    workspaceId: string;
    command: string;
  }>;
  // Active tab id is workspace-scoped: switching workspaces preserves each
  // workspace's last-active tab independently.
  activeTerminalTabId: Record<string, number | null>;
  /// Per workspace: `true` while the main pane shows the workspace's active
  /// terminal tab instead of the chat. Terminals live in the workspace tab
  /// strip beside chats, so this is that strip's "a terminal tab is
  /// selected" bit. Selecting a chat, diff or file tab clears it.
  /// Ephemeral: after a restart every workspace opens on its chat.
  terminalViewByWorkspace: Record<string, boolean>;
  /// Per workspace: the terminal tab ids the strip shows (see
  /// `stripTerminalTabs`). A tab joins when the user opens or selects it, or
  /// a setup script starts, so rows nobody opened (the backend's Claudette
  /// terminal, the old bottom panel's auto-created "Terminal 1") stay out of
  /// the strip. Persisted in view state, so opened tabs survive a restart.
  revealedTerminalTabIds: Record<string, number[]>;
  /// Currently-running foreground commands, keyed by `wsId` then by `ptyId`.
  /// An entry exists only while that PTY's foreground command is running —
  /// it's added on `pty-command-detected`, removed on `pty-command-stopped`
  /// or `pty-exit`. The sidebar renders one row per entry, so a workspace
  /// with two terminals running `nxv dev` and `sleep 30` shows both.
  workspaceTerminalCommands: Record<string, Record<number, string | null>>;
  setTerminalTabs: (wsId: string, tabs: TerminalTab[]) => void;
  addTerminalTab: (wsId: string, tab: TerminalTab) => void;
  removeTerminalTab: (wsId: string, tabId: number) => void;
  upsertAgentTaskTerminalTab: (
    wsId: string,
    sessionId: string,
    tab: TerminalTab,
  ) => void;
  setActiveTerminalTab: (wsId: string, id: number | null) => void;
  /** Make a terminal tab the workspace's main pane: reveal it in the strip,
   *  activate it, and release any file or diff selection that would
   *  otherwise win over it. */
  selectTerminalTab: (wsId: string, tabId: number) => void;
  /** Show (or leave) the terminal view for one workspace. Turning it on
   *  releases the file and diff selection so the terminal is what shows. */
  setTerminalViewActive: (wsId: string, active: boolean) => void;
  /** Add a Claudette terminal tab to the strip without selecting it. */
  revealTerminalTab: (wsId: string, tabId: number) => void;
  /** Take a Claudette terminal tab back out of the strip (its row and
   *  transcript stay). */
  concealTerminalTab: (wsId: string, tabId: number) => void;
  /** Toggle the selected workspace's terminal view. */
  toggleTerminalPanel: () => void;
  /** Set the selected workspace's terminal view. */
  setTerminalPanelVisible: (visible: boolean) => void;
  setWorkspaceRunningCommand: (
    wsId: string,
    ptyId: number,
    command: string | null,
  ) => void;
  clearWorkspaceRunningCommand: (wsId: string, ptyId: number) => void;
  enqueueTerminalCommand: (wsId: string, command: string) => void;
  completeTerminalCommand: (id: string) => void;

  // Per-tab split-pane layout (ephemeral — not persisted). Keyed by tab id.
  terminalPaneTrees: Record<number, TerminalPaneNode>;
  // Active leaf id per tab — which pane receives focus and keyboard shortcuts.
  activeTerminalPaneId: Record<number, TerminalPaneNodeId>;
  // Maximum leaves per tab before splits are refused. Exposed on state so
  // the UI can disable the split button at the cap.
  terminalPaneMaxLeaves: number;
  // Ensure a tab has a pane tree; no-op if one already exists. Returns the
  // (possibly pre-existing) root leaf id for convenience.
  ensurePaneTree: (tabId: number) => TerminalPaneNodeId;
  setPaneTree: (tabId: number, tree: TerminalPaneNode) => void;
  // Split the given leaf in two. Returns the id of the newly-created leaf,
  // or null if the split was refused (cap reached, leaf not in tree, etc).
  splitPane: (
    tabId: number,
    leafId: TerminalPaneNodeId,
    direction: TerminalSplitDirection,
  ) => TerminalPaneNodeId | null;
  // Close a single pane. Returns the id of the newly-focused leaf, or null
  // if the pane was the sole leaf (caller should close the tab instead).
  closePane: (
    tabId: number,
    leafId: TerminalPaneNodeId,
  ) => TerminalPaneNodeId | null;
  setActivePane: (tabId: number, leafId: TerminalPaneNodeId) => void;
  setPaneSizes: (
    tabId: number,
    splitId: TerminalPaneNodeId,
    sizes: [number, number],
  ) => void;
  setPanePtyId: (
    tabId: number,
    leafId: TerminalPaneNodeId,
    ptyId: number,
  ) => void;
  setPaneSpawnError: (
    tabId: number,
    leafId: TerminalPaneNodeId,
    error: string | null,
  ) => void;
  /** Forget a leaf's PTY while keeping the pane. Used before closing the
   *  PTYs of a sleeping workspace, so the `pty-exit` handler (which closes
   *  the pane, and the tab with its last pane) no longer matches it and the
   *  tab survives to respawn a shell on wake. */
  detachPanePty: (tabId: number, leafId: TerminalPaneNodeId) => void;
}

export const createTerminalSlice: StateCreator<
  AppState,
  [],
  [],
  TerminalSlice
> = (set, get) => ({
  terminalTabs: {},
  agentBackgroundTasksBySessionId: {},
  pendingTerminalCommands: [],
  activeTerminalTabId: {},
  terminalViewByWorkspace: {},
  revealedTerminalTabIds: {},
  workspaceTerminalCommands: {},
  setTerminalTabs: (wsId, tabs) =>
    set((s) => ({
      terminalTabs: { ...s.terminalTabs, [wsId]: orderTerminalTabs(tabs) },
    })),
  addTerminalTab: (wsId, tab) =>
    // A tab added here comes from a user action (the "+" menu's Terminal,
    // a queued "run in terminal" command), so it becomes the main pane.
    set((s) => ({
      terminalTabs: {
        ...s.terminalTabs,
        [wsId]: orderTerminalTabs([...(s.terminalTabs[wsId] || []), tab]),
      },
      ...terminalSelectionPatch(s, wsId, tab.id),
    })),
  removeTerminalTab: (wsId, tabId) =>
    set((s) => {
      const allTabs = s.terminalTabs[wsId] || [];
      const tabs = allTabs.filter((t) => t.id !== tabId);
      // Drop the tab's pane tree and active-pane entry. The terminal panel
      // cleans up xterm instances by observing the terminalTabs map, and
      // we never want stale pane state to leak if the tab id is later
      // reused.
      const nextTrees = { ...s.terminalPaneTrees };
      delete nextTrees[tabId];
      const nextActivePane = { ...s.activeTerminalPaneId };
      delete nextActivePane[tabId];
      const nextTasks = Object.fromEntries(
        Object.entries(s.agentBackgroundTasksBySessionId)
          .map(([sessionId, sessionTabs]) => [
            sessionId,
            sessionTabs.filter((t) => t.id !== tabId),
          ])
          .filter(([, sessionTabs]) => sessionTabs.length > 0),
      );
      const revealed = s.revealedTerminalTabIds[wsId];
      const nextRevealed = revealed?.includes(tabId)
        ? revealed.filter((id) => id !== tabId)
        : revealed;
      return {
        terminalTabs: { ...s.terminalTabs, [wsId]: tabs },
        agentBackgroundTasksBySessionId: nextTasks,
        ...stripFallbackPatch(s, wsId, allTabs, tabs, nextRevealed, tabId),
        terminalPaneTrees: nextTrees,
        activeTerminalPaneId: nextActivePane,
        revealedTerminalTabIds:
          nextRevealed === revealed
            ? s.revealedTerminalTabIds
            : { ...s.revealedTerminalTabIds, [wsId]: nextRevealed ?? [] },
      };
    }),
  upsertAgentTaskTerminalTab: (wsId, sessionId, tab) =>
    set((s) => {
      const existingTabs = s.terminalTabs[wsId] ?? [];
      const sessionTabsPruned = existingTabs.filter(
        (t) =>
          !(
            t.kind === "agent_task" &&
            t.agent_chat_session_id === sessionId &&
            t.id !== tab.id
          ),
      );
      const existingIndex = sessionTabsPruned.findIndex((t) => t.id === tab.id);
      const tabs =
        existingIndex >= 0
          ? sessionTabsPruned.map((t) => (t.id === tab.id ? tab : t))
          : [...sessionTabsPruned, tab];
      return {
        terminalTabs: { ...s.terminalTabs, [wsId]: orderTerminalTabs(tabs) },
        agentBackgroundTasksBySessionId: {
          ...s.agentBackgroundTasksBySessionId,
          [sessionId]: [tab],
        },
      };
    }),
  setActiveTerminalTab: (wsId, id) =>
    set((s) => ({
      activeTerminalTabId: { ...s.activeTerminalTabId, [wsId]: id },
    })),
  selectTerminalTab: (wsId, tabId) =>
    set((s) => terminalSelectionPatch(s, wsId, tabId)),
  setTerminalViewActive: (wsId, active) =>
    set((s) => {
      if (active) {
        return {
          ...releaseOtherSelections(s, wsId),
          terminalViewByWorkspace: { ...s.terminalViewByWorkspace, [wsId]: true },
        };
      }
      return leaveTerminalViewPatch(s, wsId);
    }),
  revealTerminalTab: (wsId, tabId) =>
    set((s) => {
      const revealed = s.revealedTerminalTabIds[wsId] ?? [];
      if (revealed.includes(tabId)) return {};
      return {
        revealedTerminalTabIds: {
          ...s.revealedTerminalTabIds,
          [wsId]: [...revealed, tabId],
        },
      };
    }),
  concealTerminalTab: (wsId, tabId) =>
    set((s) => {
      const revealed = s.revealedTerminalTabIds[wsId] ?? [];
      if (!revealed.includes(tabId)) return {};
      const nextRevealed = revealed.filter((id) => id !== tabId);
      const tabs = s.terminalTabs[wsId] ?? [];
      return {
        ...stripFallbackPatch(s, wsId, tabs, tabs, nextRevealed, tabId),
        revealedTerminalTabIds: {
          ...s.revealedTerminalTabIds,
          [wsId]: nextRevealed,
        },
      };
    }),
  toggleTerminalPanel: () => {
    const wsId = get().selectedWorkspaceId;
    if (!wsId) return;
    get().setTerminalViewActive(wsId, !get().terminalViewByWorkspace[wsId]);
  },
  setTerminalPanelVisible: (visible) => {
    const wsId = get().selectedWorkspaceId;
    if (!wsId) return;
    get().setTerminalViewActive(wsId, visible);
  },
  setWorkspaceRunningCommand: (wsId, ptyId, command) =>
    set((s) => {
      const wsMap = { ...(s.workspaceTerminalCommands[wsId] ?? {}) };
      wsMap[ptyId] = command;
      return {
        workspaceTerminalCommands: {
          ...s.workspaceTerminalCommands,
          [wsId]: wsMap,
        },
      };
    }),
  clearWorkspaceRunningCommand: (wsId, ptyId) =>
    set((s) => {
      const wsMap = s.workspaceTerminalCommands[wsId];
      if (!wsMap || !(ptyId in wsMap)) return {};
      const next = { ...wsMap };
      delete next[ptyId];
      const nextOuter = { ...s.workspaceTerminalCommands };
      if (Object.keys(next).length === 0) {
        delete nextOuter[wsId];
      } else {
        nextOuter[wsId] = next;
      }
      return { workspaceTerminalCommands: nextOuter };
    }),
  enqueueTerminalCommand: (wsId, command) =>
    set((s) => ({
      pendingTerminalCommands: [
        ...s.pendingTerminalCommands,
        { id: crypto.randomUUID(), workspaceId: wsId, command },
      ],
      // "Run in terminal" is an explicit user action: show the terminal
      // so they can see the output.
      ...releaseOtherSelections(s, wsId),
      terminalViewByWorkspace: { ...s.terminalViewByWorkspace, [wsId]: true },
    })),
  completeTerminalCommand: (id) =>
    set((s) => ({
      pendingTerminalCommands: s.pendingTerminalCommands.filter((cmd) => cmd.id !== id),
    })),

  // Pane-tree slice. State is ephemeral: if the app restarts, every tab
  // comes back as a single-leaf tree. See `terminalPaneTree.ts` for the
  // pure tree operations these setters wrap.
  terminalPaneTrees: {},
  activeTerminalPaneId: {},
  terminalPaneMaxLeaves: 6,
  ensurePaneTree: (tabId) => {
    const existing = get().terminalPaneTrees[tabId];
    if (existing && existing.kind === "leaf") {
      const stored = get().activeTerminalPaneId[tabId];
      if (stored !== existing.id) {
        set((s) => ({
          activeTerminalPaneId: {
            ...s.activeTerminalPaneId,
            [tabId]: existing.id,
          },
        }));
      }
      return existing.id;
    }
    if (existing && existing.kind === "split") {
      // Preserve the existing split layout. Use the stored active leaf if
      // it still identifies a leaf in the tree; otherwise fall back to the
      // leftmost leaf (and backfill activeTerminalPaneId so future reads
      // don't hit this branch again).
      const leaves = allPaneLeafIds(existing);
      const stored = get().activeTerminalPaneId[tabId];
      const pick = stored && leaves.includes(stored) ? stored : leaves[0];
      if (pick !== stored) {
        set((s) => ({
          activeTerminalPaneId: {
            ...s.activeTerminalPaneId,
            [tabId]: pick,
          },
        }));
      }
      return pick;
    }
    const leaf = makePaneLeaf();
    set((s) => ({
      terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: leaf },
      activeTerminalPaneId: { ...s.activeTerminalPaneId, [tabId]: leaf.id },
    }));
    return leaf.id;
  },
  setPaneTree: (tabId, tree) =>
    set((s) => ({
      terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: tree },
    })),
  splitPane: (tabId, leafId, direction) => {
    const state = get();
    const tree = state.terminalPaneTrees[tabId];
    if (!tree) return null;
    const cap = state.terminalPaneMaxLeaves;
    if (countPaneLeaves(tree) >= cap) return null;
    const { tree: nextTree, newLeafId } = splitLeafInTree(tree, leafId, direction);
    if (!newLeafId) return null;
    set((s) => ({
      terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: nextTree },
      // Focus the freshly created pane.
      activeTerminalPaneId: { ...s.activeTerminalPaneId, [tabId]: newLeafId },
    }));
    return newLeafId;
  },
  closePane: (tabId, leafId) => {
    const state = get();
    const tree = state.terminalPaneTrees[tabId];
    if (!tree) return null;
    const { tree: nextTree, closed, promotedLeafId } = closeLeafInTree(tree, leafId);
    if (!closed || !promotedLeafId) return null;
    set((s) => ({
      terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: nextTree },
      activeTerminalPaneId: {
        ...s.activeTerminalPaneId,
        [tabId]: promotedLeafId,
      },
    }));
    return promotedLeafId;
  },
  setActivePane: (tabId, leafId) =>
    set((s) => ({
      activeTerminalPaneId: { ...s.activeTerminalPaneId, [tabId]: leafId },
    })),
  setPaneSizes: (tabId, splitId, sizes) =>
    set((s) => {
      const tree = s.terminalPaneTrees[tabId];
      if (!tree) return {};
      const next = updateSizesInTree(tree, splitId, sizes);
      if (next === tree) return {};
      return { terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: next } };
    }),
  setPanePtyId: (tabId, leafId, ptyId) =>
    set((s) => {
      const tree = s.terminalPaneTrees[tabId];
      if (!tree) return {};
      const rewrite = (n: TerminalPaneNode): TerminalPaneNode => {
        if (n.kind === "leaf") {
          return n.id === leafId ? { ...n, ptyId, spawnError: null } : n;
        }
        const l = rewrite(n.children[0]);
        const r = rewrite(n.children[1]);
        if (l === n.children[0] && r === n.children[1]) return n;
        return { ...n, children: [l, r] };
      };
      const next = rewrite(tree);
      if (next === tree) return {};
      return { terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: next } };
    }),
  detachPanePty: (tabId, leafId) =>
    set((s) => {
      const tree = s.terminalPaneTrees[tabId];
      if (!tree) return {};
      const rewrite = (n: TerminalPaneNode): TerminalPaneNode => {
        if (n.kind === "leaf") {
          return n.id === leafId && n.ptyId != null
            ? { ...n, ptyId: undefined }
            : n;
        }
        const l = rewrite(n.children[0]);
        const r = rewrite(n.children[1]);
        if (l === n.children[0] && r === n.children[1]) return n;
        return { ...n, children: [l, r] };
      };
      const next = rewrite(tree);
      if (next === tree) return {};
      return { terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: next } };
    }),
  setPaneSpawnError: (tabId, leafId, error) =>
    set((s) => {
      const tree = s.terminalPaneTrees[tabId];
      if (!tree) return {};
      const rewrite = (n: TerminalPaneNode): TerminalPaneNode => {
        if (n.kind === "leaf") {
          if (n.id !== leafId) return n;
          // Clear ptyId whenever an error is recorded — use `!= null` so
          // an empty-string error still invalidates ptyId (truthy check
          // would miss `""` and leave the UI talking to a dead PTY).
          return {
            ...n,
            spawnError: error,
            ...(error != null ? { ptyId: undefined } : {}),
          };
        }
        const l = rewrite(n.children[0]);
        const r = rewrite(n.children[1]);
        if (l === n.children[0] && r === n.children[1]) return n;
        return { ...n, children: [l, r] };
      };
      const next = rewrite(tree);
      if (next === tree) return {};
      return { terminalPaneTrees: { ...s.terminalPaneTrees, [tabId]: next } };
    }),
});
