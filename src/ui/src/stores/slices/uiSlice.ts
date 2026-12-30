import { leaveSettingsSection } from "../../hooks/useSettingsLeaveGuard";
import type { StateCreator } from "zustand";
import type { AttachmentInput } from "../../types";
import type {
  PluginSettingsIntent,
  PluginSettingsTab,
} from "../../types/plugins";
import type { AppState } from "../useAppStore";
import type { MetricsRange } from "../../types/metrics";
import type {
  DashboardGroupBy,
  DashboardStatusFilter,
} from "../../components/dashboard/dashboardModel";
import type {
  SidebarGroupBy,
  SidebarRepoFilter,
  SidebarSortBy,
} from "../../utils/sidebarView";

export interface ClaudeAuthFailureState {
  messageId: string | null;
  error: string;
}

/** Pull the `tool` token out of a missing-CLI payload (the Tauri event
 *  shape declared in `src-tauri/src/missing_cli.rs::MissingCli`). Used by
 *  the missing-CLI dismissal logic — kept narrow so it's safe against the
 *  loosely-typed `Record<string, unknown>` we pass through `modalData`. */
function readTool(payload: Record<string, unknown> | null | undefined): string | null {
  if (!payload) return null;
  const v = payload.tool;
  return typeof v === "string" && v.length > 0 ? v : null;
}

/** A document open beside the chat. */
export interface DocumentPaneState {
  documentId: string;
  /** `null` is the current version. */
  version: number | null;
  /** A version to compare `version` against, or `null` for none. */
  compareTo: number | null;
}

/** Starting width of the document pane beside the chat. */
export const DEFAULT_DOCUMENT_PANE_WIDTH = 520;

/** The document pane for the selected workspace, or `null`. A pane opened in
 *  one workspace is never shown in another; switching back shows it again. */
export function selectVisibleDocumentPane(s: {
  documentPane: DocumentPaneState | null;
  documentPaneWorkspaceId: string | null;
  selectedWorkspaceId: string | null;
}): DocumentPaneState | null {
  if (s.documentPane === null || s.selectedWorkspaceId === null) return null;
  return s.documentPaneWorkspaceId === s.selectedWorkspaceId ? s.documentPane : null;
}

export interface UiSlice {
  metaKeyHeld: boolean;
  setMetaKeyHeld: (held: boolean) => void;
  sidebarVisible: boolean;
  rightSidebarVisible: boolean;
  sidebarWidth: number;
  rightSidebarWidth: number;
  terminalHeight: number;
  composerHeight: number;
  rightSidebarTabByWorkspace: Record<string, "files" | "changes" | "tasks">;
  sidebarGroupBy: SidebarGroupBy;
  /** Order inside each sidebar group. "manual" is the drag order. */
  sidebarSortBy: SidebarSortBy;
  /** "all", or the ids of the projects picked in the view menu. */
  sidebarRepoFilter: SidebarRepoFilter;
  sidebarShowArchived: boolean;
  sidebarShowTurnCount: boolean;
  /** Row display: the neutral PR tag on workspace rows. */
  sidebarShowPrTag: boolean;
  /** Row display: the branch line under the workspace name. */
  sidebarShowBranch: boolean;
  /** Filter-menu toggle: drop sleeping workspaces from the sidebar. */
  sidebarHideSleeping: boolean;
  /** Filter-menu toggle: drop workspaces on their repo's base branch. */
  sidebarHideBaseBranch: boolean;
  manualWorkspaceOrderByRepo: Record<string, "manual">;
  repoCollapsed: Record<string, boolean>;
  statusGroupCollapsed: Record<string, boolean>;
  /** Factory groups the user has expanded in the sidebar, keyed by factory
   *  id. Inverse of `repoCollapsed`: a factory is collapsed unless its key is
   *  present, and the key is deleted (never `false`) when it collapses again.
   *  UI-only, never persisted, and never set by workspace creation. */
  factoryExpanded: Record<string, boolean>;
  fuzzyFinderOpen: boolean;
  commandPaletteOpen: boolean;
  commandPaletteInitialMode: "file" | null;
  toggleSidebar: () => void;
  toggleRightSidebar: () => void;
  setRightSidebarTabForWorkspace: (workspaceId: string, tab: "files" | "changes" | "tasks") => void;
  setSidebarWidth: (w: number) => void;
  setRightSidebarWidth: (w: number) => void;
  setTerminalHeight: (h: number) => void;
  setComposerHeight: (h: number) => void;
  setSidebarGroupBy: (g: SidebarGroupBy) => void;
  setSidebarSortBy: (s: SidebarSortBy) => void;
  setSidebarRepoFilter: (filter: SidebarRepoFilter) => void;
  setSidebarShowArchived: (show: boolean) => void;
  setSidebarShowTurnCount: (show: boolean) => void;
  setSidebarShowPrTag: (show: boolean) => void;
  setSidebarShowBranch: (show: boolean) => void;
  setSidebarHideSleeping: (hide: boolean) => void;
  setSidebarHideBaseBranch: (hide: boolean) => void;
  setManualWorkspaceOrderByRepo: (
    modes: Record<string, "manual">,
  ) => void;
  markWorkspaceOrderManual: (repoId: string) => void;
  clearManualWorkspaceOrder: (repoId: string) => void;
  toggleRepoCollapsed: (id: string) => void;
  /** Force a repo group expanded — used after workspace creation so a
   *  freshly minted workspace is never hidden inside a collapsed parent. */
  expandRepo: (id: string) => void;
  toggleStatusGroupCollapsed: (id: string) => void;
  toggleFactoryExpanded: (id: string) => void;
  /** Expand a factory group; used when the user jumps to a worker inside it. */
  expandFactory: (id: string) => void;
  toggleFuzzyFinder: () => void;
  toggleCommandPalette: () => void;
  openCommandPaletteFileMode: () => void;
  clearCommandPaletteInitialMode: () => void;

  // Settings page
  settingsOpen: boolean;
  settingsSection: string | null;
  settingsFocus: string | null;
  /** Number of dismissible overlays currently open inside Settings
   *  (custom popovers, dropdowns, modals, rebind capture). Used by the
   *  global Escape handler to peel inner layers before exiting Settings —
   *  see useKeyboardShortcuts and the useSettingsOverlay hook. */
  settingsOverlayCount: number;
  openSettings: (section?: string, focus?: string | null) => void;
  closeSettings: () => void;
  setSettingsSection: (section: string) => void;
  clearSettingsFocus: () => void;

  // Scheduler page ("Loops and Schedules" — main's `agent_scheduled_tasks`).
  schedulerOpen: boolean;
  /** Opens the Loops and Schedules view. Passing ANY `prefill` object (even
   *  empty / session-only) also opens the create-task modal, pre-populated —
   *  that's how `/schedule` and `/loop` request the dialog. The sidebar clock
   *  button calls it with no argument to open just the page. */
  openScheduler: (prefill?: {
    sessionId?: string;
    prompt?: string;
    fireAt?: string;
    cronExpr?: string;
    mode?: "wakeup" | "cron";
  }) => void;
  closeScheduler: () => void;

  // Documents library. Like the scheduler it replaces the center view, and
  // opening it closes Settings and the scheduler (and the reverse). Never
  // persisted.
  documentsOpen: boolean;
  openDocuments: () => void;
  closeDocuments: () => void;

  // Claudette Chat (ephemeral app-level assistant). Can open as a top-level
  // center view or as a right-hand companion drawer over the active workspace.
  // UI-only, never persisted.
  claudetteChatOpen: boolean;
  openClaudetteChat: () => void;
  closeClaudetteChat: () => void;
  toggleClaudetteChat: () => void;
  claudetteChatDrawerOpen: boolean;
  openClaudetteChatDrawer: () => void;
  closeClaudetteChatDrawer: () => void;
  toggleClaudetteChatDrawer: () => void;
  /** The document shown beside the chat. `version: null` is the current
   *  version; `compareTo` is a version to compare it against. */
  documentPane: DocumentPaneState | null;
  openDocumentPane: (
    documentId: string,
    version?: number | null,
    compareTo?: number | null,
  ) => void;
  closeDocumentPane: () => void;
  /** The workspace that was selected when `documentPane` was opened. The
   *  pane shows only in that workspace (see `selectVisibleDocumentPane`). */
  documentPaneWorkspaceId: string | null;
  /** Width of the pane beside the chat, in pixels. UI-only, never persisted. */
  documentPaneWidth: number;
  setDocumentPaneWidth: (width: number) => void;
  pushSettingsOverlay: () => void;
  popSettingsOverlay: () => void;
  claudeAuthFailure: ClaudeAuthFailureState | null;
  resolvedClaudeAuthFailureMessageId: string | null;
  chatAuthLoginPanelOpen: boolean;
  chatAuthLoginRequestId: number;
  chatAuthLoginStartedRequestId: number | null;
  setClaudeAuthFailure: (failure: ClaudeAuthFailureState | null) => void;
  setResolvedClaudeAuthFailureMessageId: (messageId: string | null) => void;
  openChatAuthLoginPanel: () => void;
  closeChatAuthLoginPanel: () => void;
  setChatAuthLoginStartedRequestId: (requestId: number | null) => void;
  pluginSettingsTab: PluginSettingsTab;
  pluginSettingsRepoId: string | null;
  pluginSettingsIntent: PluginSettingsIntent | null;
  pluginRefreshToken: number;
  openPluginSettings: (intent?: Partial<PluginSettingsIntent>) => void;
  setPluginSettingsTab: (tab: PluginSettingsTab) => void;
  setPluginSettingsRepoId: (repoId: string | null) => void;
  clearPluginSettingsIntent: () => void;
  bumpPluginRefreshToken: () => void;
  /** Voice provider whose details panel should be expanded on next render
   *  of PluginsSettings. Set when the user clicks the mic button and is
   *  redirected to settings to grant permissions / install models, so the
   *  user lands directly on the action they need to take. Cleared once the
   *  panel has consumed the focus. */
  voiceProviderFocus: string | null;
  focusVoiceProvider: (providerId: string | null) => void;

  // Modals
  activeModal: string | null;
  modalData: Record<string, unknown>;
  openModal: (name: string, data?: Record<string, unknown>) => void;
  closeModal: () => void;

  /** Latest missing-CLI guidance reported by the backend.
   *
   *  Cached so any surface that wants to re-open the modal on demand (e.g.
   *  `ChatErrorBanner`'s inline "View install options" link) can do so
   *  without re-fetching from the backend. */
  lastMissingCli: Record<string, unknown> | null;
  setLastMissingCli: (data: Record<string, unknown> | null) => void;

  /** Tools the user has explicitly dismissed the missing-CLI modal for in
   *  this app session. The first time the backend emits a `missing-dependency`
   *  for a tool, the modal auto-opens (so non-chat surfaces — auth,
   *  repository, SCM, plugin settings — still surface install guidance the
   *  way they always have). After the user closes the modal, subsequent
   *  events for the same tool only refresh the cache; the auto-open is
   *  suppressed so a high-frequency surface like chat-send doesn't
   *  re-pop the modal on every retry. The inline link still opens the
   *  modal on demand and clears the dismissal — see
   *  [`openMissingCliModal`]. */
  missingCliDismissedTools: string[];
  /** Auto-open hook fired by the `missing-dependency` listener — caches
   *  the guidance and opens the modal unless the tool is in the dismissed
   *  list. */
  reportMissingCli: (data: Record<string, unknown>) => void;
  /** Open `missingCli` modal using the cached guidance. Always opens
   *  (regardless of dismissal state) and clears the dismissal flag for
   *  the cached tool — explicit user action overrides snooze. No-op when
   *  no guidance has been cached yet. */
  openMissingCliModal: () => void;

  /** Latest missing-worktree path reported by the backend.
   *
   *  Mirrors `lastMissingCli` for the sibling `missing-worktree` event so
   *  per-workspace surfaces (chat banner, sidebar warning) can render a
   *  recovery affordance keyed to the path. */
  lastMissingWorktree: string | null;
  setLastMissingWorktree: (path: string | null) => void;

  // Chat input prefill (e.g. after rollback)
  chatInputPrefill: string | null;
  setChatInputPrefill: (text: string | null) => void;
  /** Text to add to the composer without replacing a draft (the right
   *  rail's "Commit…"): appended on a new paragraph when the composer
   *  already holds text. Consumed and cleared by the composer. */
  chatInputAppend: string | null;
  setChatInputAppend: (text: string | null) => void;
  pendingAttachmentsPrefill: AttachmentInput[] | null;
  setPendingAttachmentsPrefill: (atts: AttachmentInput[] | null) => void;

  // Dashboard filters. UI-only: never persisted, reset on reload.
  /** Window for the stat tiles and analytics. */
  dashboardRange: MetricsRange;
  /** Search over workspace name, branch and project. */
  dashboardQuery: string;
  dashboardStatusFilter: DashboardStatusFilter;
  dashboardGroupBy: DashboardGroupBy;
  /** Collapsed workspace groups, keyed `${groupBy}:${groupKey}`. */
  dashboardCollapsedGroups: Record<string, true>;
  setDashboardRange: (range: MetricsRange) => void;
  setDashboardQuery: (query: string) => void;
  setDashboardStatusFilter: (filter: DashboardStatusFilter) => void;
  setDashboardGroupBy: (groupBy: DashboardGroupBy) => void;
  toggleDashboardGroupCollapsed: (key: string) => void;
  /** Clear the search and the status filter (the empty-state action). */
  clearDashboardFilters: () => void;
}

export const createUiSlice: StateCreator<AppState, [], [], UiSlice> = (
  set,
  get,
) => ({
  metaKeyHeld: false,
  setMetaKeyHeld: (held) => set({ metaKeyHeld: held }),
  sidebarVisible: true,
  rightSidebarVisible: false,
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
  manualWorkspaceOrderByRepo: {},
  repoCollapsed: {},
  statusGroupCollapsed: {},
  factoryExpanded: {},
  fuzzyFinderOpen: false,
  toggleSidebar: () => set((s) => ({ sidebarVisible: !s.sidebarVisible })),
  toggleRightSidebar: () =>
    set((s) => ({ rightSidebarVisible: !s.rightSidebarVisible })),
  setRightSidebarTabForWorkspace: (workspaceId, tab) =>
    set((s) => ({
      rightSidebarTabByWorkspace: { ...s.rightSidebarTabByWorkspace, [workspaceId]: tab },
    })),
  setSidebarWidth: (w) => set({ sidebarWidth: w }),
  setRightSidebarWidth: (w) => set({ rightSidebarWidth: w }),
  setTerminalHeight: (h) => set({ terminalHeight: h }),
  setComposerHeight: (h) => set({ composerHeight: h }),
  setSidebarGroupBy: (g) => set({ sidebarGroupBy: g }),
  setSidebarSortBy: (sortBy) => set({ sidebarSortBy: sortBy }),
  setSidebarRepoFilter: (filter) => set({ sidebarRepoFilter: filter }),
  setSidebarShowArchived: (show) => set({ sidebarShowArchived: show }),
  setSidebarShowTurnCount: (show) => set({ sidebarShowTurnCount: show }),
  setSidebarShowPrTag: (show) => set({ sidebarShowPrTag: show }),
  setSidebarShowBranch: (show) => set({ sidebarShowBranch: show }),
  setSidebarHideSleeping: (hide) => set({ sidebarHideSleeping: hide }),
  setSidebarHideBaseBranch: (hide) => set({ sidebarHideBaseBranch: hide }),
  setManualWorkspaceOrderByRepo: (modes) =>
    set({ manualWorkspaceOrderByRepo: modes }),
  markWorkspaceOrderManual: (repoId) =>
    set((s) => ({
      manualWorkspaceOrderByRepo: {
        ...s.manualWorkspaceOrderByRepo,
        [repoId]: "manual",
      },
    })),
  clearManualWorkspaceOrder: (repoId) =>
    set((s) => {
      if (!(repoId in s.manualWorkspaceOrderByRepo)) return s;
      const next = { ...s.manualWorkspaceOrderByRepo };
      delete next[repoId];
      return { manualWorkspaceOrderByRepo: next };
    }),
  toggleRepoCollapsed: (id) =>
    set((s) => {
      // Maintain the "absence === expanded" invariant by deleting the key
      // when toggling back to expanded, instead of writing `false`. Without
      // this the map accumulates stale `false` entries that expandRepo
      // would otherwise need to clean up post-hoc.
      if (s.repoCollapsed[id]) {
        const next = { ...s.repoCollapsed };
        delete next[id];
        return { repoCollapsed: next };
      }
      return {
        repoCollapsed: { ...s.repoCollapsed, [id]: true },
      };
    }),
  expandRepo: (id) =>
    set((s) => {
      // No-op only when the key is truly absent (the canonical "expanded"
      // state). A present-but-`false` entry is stale and gets cleaned up
      // here so the map stays canonical regardless of how callers wrote
      // it. Avoids subscriber churn when there's nothing to do.
      if (!(id in s.repoCollapsed)) return s;
      const next = { ...s.repoCollapsed };
      delete next[id];
      return { repoCollapsed: next };
    }),
  toggleStatusGroupCollapsed: (id) =>
    set((s) => ({
      statusGroupCollapsed: {
        ...s.statusGroupCollapsed,
        [id]: !s.statusGroupCollapsed[id],
      },
    })),
  toggleFactoryExpanded: (id) =>
    set((s) => {
      if (s.factoryExpanded[id]) {
        const next = { ...s.factoryExpanded };
        delete next[id];
        return { factoryExpanded: next };
      }
      return { factoryExpanded: { ...s.factoryExpanded, [id]: true } };
    }),
  expandFactory: (id) =>
    set((s) =>
      s.factoryExpanded[id]
        ? s
        : { factoryExpanded: { ...s.factoryExpanded, [id]: true } },
    ),
  toggleFuzzyFinder: () =>
    set((s) => ({ fuzzyFinderOpen: !s.fuzzyFinderOpen })),
  commandPaletteOpen: false,
  commandPaletteInitialMode: null,
  toggleCommandPalette: () =>
    set((s) => ({ commandPaletteOpen: !s.commandPaletteOpen })),
  openCommandPaletteFileMode: () =>
    set({ commandPaletteOpen: true, commandPaletteInitialMode: "file" }),
  clearCommandPaletteInitialMode: () =>
    set({ commandPaletteInitialMode: null }),

  // Settings page
  settingsOpen: false,
  settingsSection: null,
  settingsFocus: null,
  settingsOverlayCount: 0,
  pushSettingsOverlay: () =>
    set((s) => ({ settingsOverlayCount: s.settingsOverlayCount + 1 })),
  popSettingsOverlay: () =>
    set((s) => ({
      settingsOverlayCount: Math.max(0, s.settingsOverlayCount - 1),
    })),
  claudeAuthFailure: null,
  resolvedClaudeAuthFailureMessageId: null,
  chatAuthLoginPanelOpen: false,
  chatAuthLoginRequestId: 0,
  chatAuthLoginStartedRequestId: null,
  openSettings: (section = "general", focus = null) => {
    if (section === "workflows") return get().openWorkflows();
    const nextSection = focus === "claude-auth" && section === "general" ? "models" : section;
    const resetMarketplaceIntent = nextSection === "claude-code-plugins";
    const open = () =>
      set((state) => ({
        settingsOpen: true,
        schedulerOpen: false,
        documentsOpen: false,
        workflowsOpen: false,
        claudetteChatOpen: false,
        settingsSection: nextSection,
        settingsFocus: focus,
        pluginSettingsIntent: resetMarketplaceIntent
          ? null
          : state.pluginSettingsIntent,
        pluginSettingsRepoId: resetMarketplaceIntent
          ? null
          : state.pluginSettingsRepoId,
        pluginSettingsTab: resetMarketplaceIntent
          ? "available"
          : state.pluginSettingsTab,
      }));
    if (nextSection === get().settingsSection) open();
    // Settings may be mounted but hidden: show it, so the section's question can be seen.
    else if (leaveSettingsSection(open)) set({ settingsOpen: true, schedulerOpen: false, documentsOpen: false, claudetteChatOpen: false, workflowsOpen: false });
  },

  // Scheduler page
  schedulerOpen: false,
  openScheduler: (prefill) => {
    // Any prefill object (even session-only, e.g. no-args `/schedule`) is a
    // request to open the create-task dialog. The sidebar clock button passes
    // nothing, opening just the page.
    set({
      schedulerOpen: true,
      settingsOpen: false,
      documentsOpen: false,
      workflowsOpen: false,
      claudetteChatOpen: false,
      ...(prefill !== undefined
        ? { activeModal: "createScheduledTask", modalData: { ...prefill } }
        : {}),
    });
  },
  closeScheduler: () => set({ schedulerOpen: false }),

  // Documents library
  documentsOpen: false,
  openDocuments: () =>
    set({
      documentsOpen: true,
      workflowsOpen: false,
      settingsOpen: false,
      schedulerOpen: false,
      claudetteChatOpen: false,
    }),
  closeDocuments: () => set({ documentsOpen: false }),

  // Claudette Chat (top-level view + companion drawer)
  claudetteChatOpen: false,
  openClaudetteChat: () =>
    set({
      claudetteChatOpen: true,
      claudetteChatDrawerOpen: false,
      settingsOpen: false,
      schedulerOpen: false,
      documentsOpen: false,
      workflowsOpen: false,
    }),
  closeClaudetteChat: () => set({ claudetteChatOpen: false }),
  toggleClaudetteChat: () =>
    set((s) =>
      s.claudetteChatOpen
        ? { claudetteChatOpen: false }
        : {
            claudetteChatOpen: true,
            claudetteChatDrawerOpen: false,
            settingsOpen: false,
            schedulerOpen: false,
            documentsOpen: false,
            workflowsOpen: false,
          },
    ),
  claudetteChatDrawerOpen: false,
  openClaudetteChatDrawer: () =>
    set({
      claudetteChatDrawerOpen: true,
      claudetteChatOpen: false,
    }),
  closeClaudetteChatDrawer: () => set({ claudetteChatDrawerOpen: false }),
  toggleClaudetteChatDrawer: () =>
    set((s) =>
      s.claudetteChatDrawerOpen
        ? { claudetteChatDrawerOpen: false }
        : {
            claudetteChatDrawerOpen: true,
            claudetteChatOpen: false,
          },
    ),
  documentPane: null,
  openDocumentPane: (documentId, version = null, compareTo = null) =>
    set((s) => ({
      documentPane: { documentId, version, compareTo },
      documentPaneWorkspaceId: s.selectedWorkspaceId,
    })),
  closeDocumentPane: () => set({ documentPane: null, documentPaneWorkspaceId: null }),
  documentPaneWorkspaceId: null,
  documentPaneWidth: DEFAULT_DOCUMENT_PANE_WIDTH,
  setDocumentPaneWidth: (width) => set({ documentPaneWidth: width }),
  closeSettings: () => {
    leaveSettingsSection(() =>
      set({
        settingsOpen: false,
        settingsSection: null,
        settingsFocus: null,
        settingsOverlayCount: 0,
        pluginSettingsIntent: null,
        pluginSettingsRepoId: null,
      }),
    );
  },
  setSettingsSection: (section) => {
    if (section === "workflows") {
      leaveSettingsSection(() => {
        set({ settingsSection: null, settingsFocus: null });
        get().openWorkflows();
      });
      return;
    }
    const resetMarketplaceIntent = section === "claude-code-plugins";
    const show = () =>
      set((state) => ({
        settingsSection: section,
        settingsFocus: null,
        pluginSettingsIntent: resetMarketplaceIntent
          ? null
          : state.pluginSettingsIntent,
        pluginSettingsRepoId: resetMarketplaceIntent
          ? null
          : state.pluginSettingsRepoId,
        pluginSettingsTab: resetMarketplaceIntent
          ? "available"
          : state.pluginSettingsTab,
      }));
    if (section === get().settingsSection) show();
    else leaveSettingsSection(show);
  },
  clearSettingsFocus: () => set({ settingsFocus: null }),
  setClaudeAuthFailure: (failure) => set({ claudeAuthFailure: failure }),
  setResolvedClaudeAuthFailureMessageId: (messageId) =>
    set({ resolvedClaudeAuthFailureMessageId: messageId }),
  openChatAuthLoginPanel: () =>
    set((state) => ({
      chatAuthLoginPanelOpen: true,
      chatAuthLoginRequestId: state.chatAuthLoginRequestId + 1,
    })),
  closeChatAuthLoginPanel: () =>
    set({
      chatAuthLoginPanelOpen: false,
      chatAuthLoginStartedRequestId: null,
    }),
  setChatAuthLoginStartedRequestId: (requestId) =>
    set({ chatAuthLoginStartedRequestId: requestId }),
  pluginSettingsTab: "available",
  pluginSettingsRepoId: null,
  pluginSettingsIntent: null,
  pluginRefreshToken: 0,
  openPluginSettings: (intent = {}) => {
    const open = () =>
      set((state) => {
        const mergedIntent: PluginSettingsIntent = {
          action: intent.action ?? null,
          repoId: intent.repoId ?? null,
          scope: intent.scope ?? "user",
          source: intent.source ?? null,
          tab: intent.tab ?? state.pluginSettingsTab,
          target: intent.target ?? null,
        };
        return {
          settingsOpen: true,
          schedulerOpen: false,
          documentsOpen: false,
          workflowsOpen: false,
          claudetteChatOpen: false,
          settingsSection: "claude-code-plugins",
          settingsFocus: null,
          pluginSettingsTab: mergedIntent.tab,
          pluginSettingsRepoId: mergedIntent.repoId,
          pluginSettingsIntent: mergedIntent,
        };
      });
    if (leaveSettingsSection(open)) set({ settingsOpen: true });
  },
  setPluginSettingsTab: (tab) => set({ pluginSettingsTab: tab }),
  setPluginSettingsRepoId: (repoId) => set({ pluginSettingsRepoId: repoId }),
  clearPluginSettingsIntent: () => set({ pluginSettingsIntent: null }),
  voiceProviderFocus: null,
  focusVoiceProvider: (providerId) => set({ voiceProviderFocus: providerId }),
  bumpPluginRefreshToken: () =>
    set((state) => ({ pluginRefreshToken: state.pluginRefreshToken + 1 })),

  // Modals
  activeModal: null,
  modalData: {},
  openModal: (name, data = {}) => set({ activeModal: name, modalData: data }),
  closeModal: () =>
    set((state) => {
      // Closing the missing-CLI modal records a per-tool dismissal so the
      // listener won't auto-reopen for the same tool on every subsequent
      // missing-dependency event. Inline links and explicit
      // `openMissingCliModal()` calls clear this and re-show.
      if (state.activeModal === "missingCli") {
        const tool = readTool(state.modalData);
        if (tool && !state.missingCliDismissedTools.includes(tool)) {
          return {
            activeModal: null,
            modalData: {},
            missingCliDismissedTools: [...state.missingCliDismissedTools, tool],
          };
        }
      }
      return { activeModal: null, modalData: {} };
    }),
  lastMissingCli: null,
  missingCliDismissedTools: [],
  setLastMissingCli: (data) => set({ lastMissingCli: data }),
  reportMissingCli: (data) =>
    set((state) => {
      const tool = readTool(data);
      const dismissed = tool ? state.missingCliDismissedTools.includes(tool) : false;
      // Always cache so explicit reopen has a fresh payload to render.
      // Auto-open only when not dismissed — i.e. first time per tool, or
      // after the user clicked the inline link to bring it back.
      if (dismissed) {
        return { lastMissingCli: data };
      }
      return {
        lastMissingCli: data,
        activeModal: "missingCli",
        modalData: data,
      };
    }),
  openMissingCliModal: () =>
    set((state) => {
      if (!state.lastMissingCli) return {};
      const tool = readTool(state.lastMissingCli);
      const dismissed = state.missingCliDismissedTools;
      const nextDismissed = tool ? dismissed.filter((t) => t !== tool) : dismissed;
      return {
        activeModal: "missingCli",
        modalData: state.lastMissingCli,
        missingCliDismissedTools: nextDismissed,
      };
    }),
  lastMissingWorktree: null,
  setLastMissingWorktree: (path) => set({ lastMissingWorktree: path }),

  // Chat input prefill
  chatInputPrefill: null,
  setChatInputPrefill: (text) => set({ chatInputPrefill: text }),
  chatInputAppend: null,
  setChatInputAppend: (text) => set({ chatInputAppend: text }),
  pendingAttachmentsPrefill: null,
  setPendingAttachmentsPrefill: (atts) =>
    set({ pendingAttachmentsPrefill: atts }),

  // Dashboard filters
  dashboardRange: "30d",
  dashboardQuery: "",
  dashboardStatusFilter: "all",
  dashboardGroupBy: "project",
  dashboardCollapsedGroups: {},
  setDashboardRange: (range) => set({ dashboardRange: range }),
  setDashboardQuery: (query) => set({ dashboardQuery: query }),
  setDashboardStatusFilter: (filter) => set({ dashboardStatusFilter: filter }),
  setDashboardGroupBy: (groupBy) => set({ dashboardGroupBy: groupBy }),
  toggleDashboardGroupCollapsed: (key) =>
    set((s) => {
      // Absence means expanded, so the map only ever holds collapsed keys.
      if (s.dashboardCollapsedGroups[key]) {
        const next = { ...s.dashboardCollapsedGroups };
        delete next[key];
        return { dashboardCollapsedGroups: next };
      }
      return { dashboardCollapsedGroups: { ...s.dashboardCollapsedGroups, [key]: true } };
    }),
  clearDashboardFilters: () => set({ dashboardQuery: "", dashboardStatusFilter: "all" }),
});
