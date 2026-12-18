import { memo, useRef, useState, useMemo, useCallback, useLayoutEffect } from "react";
import { useTranslation } from "react-i18next";
import i18n from "../../i18n";
import { nextRunMenuInfo } from "../../utils/nextRunDisplay";
import { upcomingTasksForWorkspace } from "../../utils/workspaceNextTasks";
import { writeText as clipboardWriteText } from "@tauri-apps/plugin-clipboard-manager";
import { useAppStore } from "../../stores/useAppStore";
import { isAgentBusy } from "../../utils/agentStatus";
import {
  archiveWorkspace,
  deleteAppSetting,
  reorderRepositories,
  reorderWorkspaces,
  renameWorkspace,
  restoreWorkspace,
  getRepoConfig,
  startLocalServer,
  openInEditor,
  openWorkspaceInTerminal,
  listChatSessions,
  markWorkspaceUnread,
} from "../../services/tauri";
import { createWorkspaceOrchestrated } from "../../hooks/useCreateWorkspace";
import { Icon, LoadingLabel } from "../ui";
import { SchedulerButton } from "./SchedulerButton";
import { DocumentsButton } from "./DocumentsButton";
import { RepoIcon } from "../shared/RepoIcon";
import { useWorkspaceSleep } from "./useWorkspaceSleep";
import { HelpMenu } from "./HelpMenu";
import { WorkspaceViewMenu } from "./WorkspaceViewMenu";
import { UsageFooterButton } from "./UsageFooterButton";
import { UpdateBanner } from "../layout/UpdateBanner";
import { ContextMenu, type ContextMenuItem } from "../shared/ContextMenu";
import { useTabDragReorder } from "../../hooks/useTabDragReorder";
import { TabDragGhost } from "../shared/TabDragGhost";
import { tooltipAttributes, tooltipForBoundHotkey } from "../../hotkeys/display";
import { isMacHotkeyPlatform } from "../../hotkeys/platform";
import type { HotkeyActionId } from "../../hotkeys/actions";
import {
  isManualWorkspaceOrder,
  workspaceOrderModeKey,
} from "../../utils/workspaceOrdering";
import {
  baseBranchMap,
  countHiddenSleeping,
  filterSidebarWorkspaces,
  isOnBaseBranch,
  type SidebarWorkspaceFilter,
} from "../../utils/sidebarJumpTargets";
import { HiddenSleepingLine } from "./HiddenSleepingLine";
import { useArchiveDeletesBranch } from "./useArchiveDeletesBranch";
import {
  computeSidebarView,
  EMPTY_ACTIVITY,
  isRepoFilterActive,
  isWorkspaceDragEnabled,
  parseSidebarActivityKey,
  sidebarActivityKey,
  viewNeedsActivity,
} from "../../utils/sidebarView";
import { SidebarGroupLabel } from "./SidebarGroupLabel";
import {
  buildWorkspaceContextMenuItems,
  workspaceContextMenuLabels,
} from "./workspaceContextMenu";
import { RemoteSections } from "./RemoteSections";
import { JumpShortcutBadge } from "./JumpShortcutBadge";
import { WorkspaceRow, type WorkspaceRowActions } from "./WorkspaceRow";
import type { SidebarRowRenderer } from "./FactoryGroup";
import { SidebarNodeRow, sidebarNodeKey } from "./SidebarNodeRow";
import {
  buildSidebarNodeGroups,
  nodeGroupJumpWorkspaces,
  sessionsNeedAttention,
  topLevelWorkspaces,
} from "./sidebarTree";
import { RepoAttentionCount } from "./RepoAttentionCount";
import type { ChatSession } from "../../types";
import styles from "./Sidebar.module.css";
import rowStyles from "./WorkspaceRow.module.css";


function pickClaudeSessionId(
  sessions: readonly ChatSession[],
  selectedSessionId: string | undefined,
): string | null {
  return (
    sessions.find(
      (session) =>
        session.id === selectedSessionId &&
        session.status === "Active" &&
        session.session_id,
    )?.session_id ??
    sessions.find(
      (session) => session.status === "Active" && session.session_id,
    )?.session_id ??
    null
  );
}

export const Sidebar = memo(function Sidebar() {
  const repositories = useAppStore((s) => s.repositories);
  const workspaces = useAppStore((s) => s.workspaces);
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const selectWorkspace = useAppStore((s) => s.selectWorkspace);
  const selectedRepositoryId = useAppStore((s) => s.selectedRepositoryId);
  const selectRepository = useAppStore((s) => s.selectRepository);
  const goToDashboard = useAppStore((s) => s.goToDashboard);
  const sidebarGroupBy = useAppStore((s) => s.sidebarGroupBy);
  const sidebarSortBy = useAppStore((s) => s.sidebarSortBy);
  const sidebarRepoFilter = useAppStore((s) => s.sidebarRepoFilter);
  const setSidebarRepoFilter = useAppStore((s) => s.setSidebarRepoFilter);
  const sidebarShowArchived = useAppStore((s) => s.sidebarShowArchived);
  const setSidebarShowArchived = useAppStore((s) => s.setSidebarShowArchived);
  const sidebarHideSleeping = useAppStore((s) => s.sidebarHideSleeping);
  const setSidebarHideSleeping = useAppStore((s) => s.setSidebarHideSleeping);
  const sidebarHideBaseBranch = useAppStore((s) => s.sidebarHideBaseBranch);
  const setSidebarHideBaseBranch = useAppStore((s) => s.setSidebarHideBaseBranch);
  const defaultBranches = useAppStore((s) => s.defaultBranches);
  // Agent state and last activity as one primitive, read only when the
  // grouping or sort needs them, so streaming doesn't re-render the list.
  const activityKey = useAppStore((s) =>
    viewNeedsActivity(s.sidebarGroupBy, s.sidebarSortBy) ? sidebarActivityKey(s) : "",
  );
  const repoCollapsed = useAppStore((s) => s.repoCollapsed);
  const toggleRepoCollapsed = useAppStore((s) => s.toggleRepoCollapsed);
  const statusGroupCollapsed = useAppStore((s) => s.statusGroupCollapsed);
  const toggleStatusGroupCollapsed = useAppStore((s) => s.toggleStatusGroupCollapsed);
  const openModal = useAppStore((s) => s.openModal);
  const openSettings = useAppStore((s) => s.openSettings);
  const updateWorkspace = useAppStore((s) => s.updateWorkspace);
  const removeWorkspace = useAppStore((s) => s.removeWorkspace);
  const markWorkspaceAsUnread = useAppStore((s) => s.markWorkspaceAsUnread);
  const addToast = useAppStore((s) => s.addToast);
  const workspaceSleep = useWorkspaceSleep();
  const setSessionsForWorkspace = useAppStore((s) => s.setSessionsForWorkspace);
  const scmSummary = useAppStore((s) => s.scmSummary);
  const factories = useAppStore((s) => s.factories);
  const tasksByFactory = useAppStore((s) => s.tasksByFactory);
  const factoryExpanded = useAppStore((s) => s.factoryExpanded);
  // Workspaces waiting on the user, as one primitive and only when it can
  // move a factory between PR buckets (`bucketForNode`).
  const attentionKey = useAppStore((s) =>
    s.sidebarGroupBy === "pr" && s.factories.length > 0
      ? Object.keys(s.sessionsByWorkspace)
          .filter((id) => sessionsNeedAttention(s.sessionsByWorkspace[id]))
          .sort()
          .join("\n")
      : "",
  );
  const setRepositories = useAppStore((s) => s.setRepositories);
  const setWorkspaces = useAppStore((s) => s.setWorkspaces);
  const manualWorkspaceOrderByRepo = useAppStore(
    (s) => s.manualWorkspaceOrderByRepo,
  );
  const markWorkspaceOrderManual = useAppStore(
    (s) => s.markWorkspaceOrderManual,
  );
  const clearManualWorkspaceOrder = useAppStore(
    (s) => s.clearManualWorkspaceOrder,
  );
  const keybindings = useAppStore((s) => s.keybindings);
  const isMac = isMacHotkeyPlatform();
  const { t } = useTranslation("sidebar");

  // Pointer-based reorder state (HTML5 drag-and-drop doesn't work in WKWebView)
  const [draggedRepoId, setDraggedRepoId] = useState<string | null>(null);
  const [dropTargetIdx, setDropTargetIdx] = useState<number | null>(null);
  const repoGroupRefs = useRef<Map<string, HTMLDivElement>>(new Map());
  const dragStartPos = useRef<{ x: number; y: number; id: string; pointerId: number } | null>(null);
  const didDragRef = useRef(false);
  const DRAG_THRESHOLD = 5; // px before drag activates
  // Per-workspace expansion state for the running-commands list. Collapsed
  // by default — the row shows a "N running" summary; clicking expands the
  // list. State lives in the component (not the store) since this is pure
  // ephemeral UI state that doesn't need to survive a reload.
  const [expandedCommandWorkspaces, setExpandedCommandWorkspaces] = useState<Set<string>>(
    () => new Set(),
  );
  const toggleCommandsExpanded = useCallback((wsId: string) => {
    setExpandedCommandWorkspaces((prev) => {
      const next = new Set(prev);
      if (next.has(wsId)) next.delete(wsId);
      else next.add(wsId);
      return next;
    });
  }, []);

  const [renamingWsId, setRenamingWsId] = useState<string | null>(null);

  const archivingRef = useRef<Set<string>>(new Set());
  const restoringRef = useRef<Set<string>>(new Set());
  // Store-backed optimistic-row state — the orchestrator
  // (`createWorkspaceOrchestrated`) writes `creatingWorkspaceRepoId`
  // for the brief window between the user click and
  // `generateWorkspaceName` returning. As soon as the slug is in
  // hand the orchestrator clears this flag and switches to the
  // optimistic placeholder-workspace pattern (`pendingCreates`); the
  // placeholder workspace itself becomes the spinner row inside the
  // repo group's normal `workspaces` list. So this flag only ever
  // drives the very-brief pre-slug indicator — typically <100ms —
  // and any caller that triggers a create still sees an
  // instantaneous "something is happening" affordance.
  const creatingWorkspaceRepoId = useAppStore((s) => s.creatingWorkspaceRepoId);
  const creatingWorkspace = creatingWorkspaceRepoId
    ? { repoId: creatingWorkspaceRepoId }
    : null;
  const [repoContextMenu, setRepoContextMenu] = useState<{
    repoId: string;
    x: number;
    y: number;
  } | null>(null);
  const [workspaceContextMenu, setWorkspaceContextMenu] = useState<{
    workspaceId: string;
    x: number;
    y: number;
  } | null>(null);

  const repoContextMenuItems = useMemo<ContextMenuItem[]>(() => {
    if (!repoContextMenu) return [];
    const repoId = repoContextMenu.repoId;
    return [
      {
        label: t("context_discover_worktrees"),
        icon: <Icon name="find-repository" size={16} />,
        // Reuse the exact flow Repository Settings runs — the modal
        // scans for worktrees, shows a "none found" state, or lets the
        // user pick which to import. The modal is the feedback, so no
        // bespoke toast is needed here.
        onSelect: () => openModal("importWorktrees", { repoId }),
      },
      {
        label: t("create.menu", { ns: "factory" }),
        icon: <Icon name="workflow" size={16} />,
        onSelect: () => openModal("createFactory", { repoId }),
      },
      { type: "separator" },
      {
        label: t("sort_workspaces_auto"),
        icon: <Icon name="sort" size={16} />,
        disabled: !isManualWorkspaceOrder(manualWorkspaceOrderByRepo, repoId),
        onSelect: async () => {
          await deleteAppSetting(workspaceOrderModeKey(repoId));
          clearManualWorkspaceOrder(repoId);
        },
      },
    ];
  }, [
    clearManualWorkspaceOrder,
    manualWorkspaceOrderByRepo,
    repoContextMenu,
    openModal,
    t,
  ]);

  // Thin wrapper around the shared orchestrator so the inline `+` button
  // and the welcome card / project view / Cmd+Shift+N hotkey all run the
  // same slug-generate → createWorkspace → expand-repo → setup-script
  // sequence. The orchestrator owns the optimistic-row state, the
  // in-flight latch, and the system-message posting; we only need to
  // surface the failure as a user-visible alert.
  //
  // `selectOnCreate` defaults to `true`. The previous explicit
  // `false` here surfaced as a duplicate "Preparing workspace
  // environment…" row in the sidebar: skipping `selectOnCreate`'s
  // branch in `useCreateWorkspace` also skipped the
  // `setCreatingWorkspaceRepoId(null)` call that clears the brief
  // pre-slug indicator. The flag stayed set throughout the IPC
  // round-trip while the backend's early `workspaces-changed`
  // emit added the real workspace row alongside it — two rows
  // visible for the entire create window. Letting the orchestrator
  // navigate to the new workspace is fine because we want the user
  // to land on the freshly created workspace anyway.
  const handleCreateWorkspace = useCallback(async (repoId: string) => {
    try {
      await createWorkspaceOrchestrated(repoId);
    } catch (e) {
      alert(
        t("create_workspace_failed", {
          error: e instanceof Error ? e.message : String(e),
        }),
      );
    }
  }, [t]);

  const sidebarFilter = useMemo<SidebarWorkspaceFilter>(
    () => ({
      showArchived: sidebarShowArchived,
      hideSleeping: sidebarHideSleeping,
      repoFilter: sidebarRepoFilter,
      hideBaseBranch: sidebarHideBaseBranch,
      baseBranchByRepo: baseBranchMap(repositories, defaultBranches),
    }),
    [repositories, defaultBranches, sidebarShowArchived, sidebarHideSleeping, sidebarRepoFilter, sidebarHideBaseBranch],
  );
  const filteredWorkspaces = useMemo(
    () => filterSidebarWorkspaces(workspaces, sidebarFilter),
    [workspaces, sidebarFilter],
  );
  const showSleeping = useCallback(() => setSidebarHideSleeping(false), [setSidebarHideSleeping]);

  // The groups and rows the sidebar paints, top to bottom, after the view
  // menu's grouping and sort. The Cmd+N handler runs the same function
  // (sidebarViewFromStore), so the visible badge and the jump target can
  // never disagree.
  const sidebarView = useMemo(
    () =>
      computeSidebarView({
        workspaces: filteredWorkspaces,
        repositories,
        repoFilter: sidebarRepoFilter,
        groupBy: sidebarGroupBy,
        sortBy: sidebarSortBy,
        scmSummary,
        manualWorkspaceOrderByRepo,
        activity: activityKey ? parseSidebarActivityKey(activityKey) : EMPTY_ACTIVITY,
        groupCollapsed: statusGroupCollapsed,
      }),
    [
      filteredWorkspaces,
      repositories,
      sidebarRepoFilter,
      sidebarGroupBy,
      sidebarSortBy,
      scmSummary,
      manualWorkspaceOrderByRepo,
      activityKey,
      statusGroupCollapsed,
    ],
  );

  // The view's groups as rows: each factory nested under its lead, and kept
  // whole (in one group) when grouped by PR or agent state.
  const nodeGroups = useMemo(() => {
    const attention = new Set(attentionKey ? attentionKey.split("\n") : []);
    return buildSidebarNodeGroups(sidebarView, sidebarGroupBy, {
      factories,
      tasksByFactory,
      scmSummary,
      needsAttention: (id) => attention.has(id),
    });
  }, [sidebarView, sidebarGroupBy, factories, tasksByFactory, scmSummary, attentionKey]);
  const factoryLeadIds = useMemo(
    () => new Set(factories.map((f) => f.lead_workspace_id)),
    [factories],
  );

  // Rows drag only in manual order: a drop persists the displayed order,
  // which under any other sort would overwrite the saved manual order.
  const workspaceDragEnabled = isWorkspaceDragEnabled(sidebarGroupBy, sidebarSortBy);

  // Workspaces in the order the sidebar renders them; the drag hook
  // hit-tests and reorders against this list. A factory drags as one unit
  // by its lead, so its workers never take part.
  const visuallyOrderedWorkspaces = useMemo(
    () => nodeGroups.flatMap((g) => topLevelWorkspaces(g.nodes)),
    [nodeGroups],
  );

  // Repo drag hit-testing counts every local repo; the project filter may
  // hide some, so drop indicators compare against these indexes.
  const localRepoIndex = useMemo(
    () =>
      new Map(
        repositories.filter((r) => !r.remote_connection_id).map((r, i) => [r.id, i] as const),
      ),
    [repositories],
  );
  const lastDisplayedRepo = sidebarView.displayedRepos[sidebarView.displayedRepos.length - 1];
  const trailingDropIdx = lastDisplayedRepo
    ? (localRepoIndex.get(lastDisplayedRepo.id) ?? -2) + 1
    : null;

  // Index from workspace id → 1-based visible position (1..9 only). A row
  // outside the first 9 gets `undefined` and no badge.
  // Workers inside a collapsed factory are skipped, as `Cmd+N` skips them.
  const jumpNumberById = useMemo(() => {
    const map = new Map<string, number>();
    const rows = nodeGroupJumpWorkspaces(
      nodeGroups,
      sidebarGroupBy,
      statusGroupCollapsed,
      factoryExpanded,
    );
    const cap = Math.min(9, rows.length);
    for (let i = 0; i < cap; i++) {
      map.set(rows[i].id, i + 1);
    }
    return map;
  }, [nodeGroups, sidebarGroupBy, statusGroupCollapsed, factoryExpanded]);
  const jumpNumberFor = useCallback((id: string) => jumpNumberById.get(id), [jumpNumberById]);

  const handleArchive = useCallback(async (wsId: string) => {
    if (archivingRef.current.has(wsId)) return;
    archivingRef.current.add(wsId);

    try {
      const preState = useAppStore.getState();
      const ws = preState.workspaces.find((w) => w.id === wsId);
      const repo = ws ? preState.repositories.find((r) => r.id === ws.repository_id) : null;

      // If this repo has an archive script and the user hasn't opted into
      // auto-run, surface a confirmation modal so they can review the script
      // and choose to run it or skip. The modal handles the archive call
      // itself (and the optimistic update) — see ConfirmArchiveScriptModal.
      if (repo) {
        let script: string | null = repo.archive_script ?? null;
        let source: "repo" | "settings" = "settings";
        try {
          const config = await getRepoConfig(repo.id);
          if (config.archive_script) {
            script = config.archive_script;
            source = "repo";
          }
        } catch {
          // No config or error reading it — fall back to per-repo override.
        }
        if (script && !repo.archive_script_auto_run) {
          openModal("confirmArchiveScript", {
            workspaceId: wsId,
            repoId: repo.id,
            script,
            source,
          });
          return;
        }
      }

      // Re-read state after the await — selection or workspace data may have
      // changed while `getRepoConfig` was in flight. Using stale state here
      // would leave snapshot/restore acting on outdated data.
      const currentState = useAppStore.getState();
      const snapshot = currentState.workspaces.find((w) => w.id === wsId);
      const wasSelected = currentState.selectedWorkspaceId === wsId;

      updateWorkspace(wsId, {
        status: "Archived",
        worktree_path: null,
        agent_status: "Stopped",
      });
      if (wasSelected) selectWorkspace(null);

      try {
        const deleted = await archiveWorkspace(wsId);
        if (deleted) {
          removeWorkspace(wsId);
        }
      } catch (e) {
        console.error("Failed to archive workspace:", e);
        // Say why (e.g. it leads an active factory), not just restore the row.
        addToast(t("archive_workspace_failed", { error: String(e) }));
        if (snapshot) {
          updateWorkspace(wsId, snapshot);
          // Only restore selection if the user hasn't navigated elsewhere
          // while the archive command was in flight.
          if (wasSelected && useAppStore.getState().selectedWorkspaceId === null) {
            selectWorkspace(wsId);
          }
        }
      }
    } finally {
      archivingRef.current.delete(wsId);
    }
  }, [updateWorkspace, removeWorkspace, selectWorkspace, openModal, addToast, t]);

  const handleRestore = useCallback(async (wsId: string) => {
    if (restoringRef.current.has(wsId)) return;
    restoringRef.current.add(wsId);
    try {
      const path = await restoreWorkspace(wsId);
      updateWorkspace(wsId, { status: "Active", worktree_path: path });
    } catch (e) {
      console.error("Failed to restore workspace:", e);
    } finally {
      restoringRef.current.delete(wsId);
    }
  }, [updateWorkspace]);

  const handleRenameSubmit = useCallback(async (wsId: string, value: string) => {
    const trimmed = value.trim();
    const ws = useAppStore.getState().workspaces.find((w) => w.id === wsId);
    if (!trimmed || trimmed === ws?.name) {
      setRenamingWsId(null);
      return;
    }
    try {
      await renameWorkspace(wsId, trimmed);
      updateWorkspace(wsId, { name: trimmed });
    } catch (e) {
      console.error("Failed to rename workspace:", e);
      addToast(t("rename_workspace_failed", { error: String(e) }));
    }
    setRenamingWsId(null);
  }, [updateWorkspace, addToast, t]);

  const archiveDeletesBranch = useArchiveDeletesBranch(workspaceContextMenu !== null);
  const workspaceContextMenuItems = useMemo<ContextMenuItem[]>(() => {
    if (!workspaceContextMenu) return [];
    const ws = workspaces.find((w) => w.id === workspaceContextMenu.workspaceId);
    if (!ws) return [];
    const nextRun = nextRunMenuInfo(
      upcomingTasksForWorkspace(useAppStore.getState().scheduledTasks, ws),
      Date.now(),
      i18n.language,
    );
    return buildWorkspaceContextMenuItems(
      {
        status: ws.status,
        worktreePath: ws.worktree_path,
        remote: false,
        sleeping: ws.sleeping,
        archiveDeletesBranch,
        nextRun,
      },
      workspaceContextMenuLabels(t),
      {
        // A factory lead's row shows the factory name, so there is no
        // workspace name to edit in place.
        rename: factoryLeadIds.has(ws.id) ? undefined : () => setRenamingWsId(ws.id),
        renameDisabledReason: factoryLeadIds.has(ws.id)
          ? t("context_rename_factory_lead_disabled")
          : undefined,
        markAsUnread: () => {
          markWorkspaceAsUnread(ws.id);
          markWorkspaceUnread(ws.id);
          addToast(t("context_marked_as_unread"));
        },
        openInFileManager: ws.worktree_path
          ? () => openInEditor(ws.worktree_path!)
          : undefined,
        openInTerminal: ws.worktree_path
          ? () => openWorkspaceInTerminal(ws.worktree_path!)
          : undefined,
        copyWorkingDirectory: ws.worktree_path
          ? async () => {
              await clipboardWriteText(ws.worktree_path!);
              addToast(t("context_copied_working_directory"));
            }
          : undefined,
        copyClaudeSessionId: async () => {
          const state = useAppStore.getState();
          let sessions = state.sessionsByWorkspace[ws.id] ?? [];
          let selectedSessionId = state.selectedSessionIdByWorkspaceId[ws.id];
          let claudeSessionId = pickClaudeSessionId(sessions, selectedSessionId);
          if (!claudeSessionId) {
            sessions = await listChatSessions(ws.id, false);
            setSessionsForWorkspace(ws.id, sessions);
            selectedSessionId =
              useAppStore.getState().selectedSessionIdByWorkspaceId[ws.id] ??
              selectedSessionId;
            claudeSessionId = pickClaudeSessionId(sessions, selectedSessionId);
          }
          if (!claudeSessionId) {
            addToast(t("context_no_claude_session_id"));
            return;
          }
          await clipboardWriteText(claudeSessionId);
          addToast(t("context_copied_claude_session_id"));
        },
        sleep: () => workspaceSleep.sleep(ws.id),
        wake: () => workspaceSleep.wake(ws.id),
        openNextRun: nextRun
          ? () => useAppStore.getState().openSchedulerForTask(nextRun.taskId)
          : undefined,
        archive: ws.status === "Active" ? () => handleArchive(ws.id) : undefined,
        restore: ws.status === "Archived" ? () => handleRestore(ws.id) : undefined,
        // Archived rows and active rows both offer Delete; an active one
        // asks the modal to show what deleting it would lose first.
        delete: () =>
          openModal("deleteWorkspace", {
            wsId: ws.id,
            wsName: ws.name,
            checkLoss: ws.status === "Active" && ws.worktree_path !== null,
          }),
      },
    );
  }, [
    addToast,
    archiveDeletesBranch,
    factoryLeadIds,
    handleArchive,
    handleRestore,
    markWorkspaceAsUnread,
    openModal,
    setSessionsForWorkspace,
    t,
    workspaceContextMenu,
    workspaceSleep,
    workspaces,
  ]);

  // Drag-reorder for workspaces inside a repo group. Disabled in "by status"
  // grouping mode (option 2A — within-repo only): when the sidebar is grouped
  // by status, sibling workspaces in a status bucket can come from different
  // repos, so the within-repo invariant doesn't apply and we simply skip the
  // pointer handlers there.
  //
  // Items are the full filtered workspace list; isSameGroup enforces that a
  // dragged workspace can only land next to a sibling in the same repo. The
  // hook handles the visual feedback (drop indicator suppressed for invalid
  // targets) and the reorder math; the onReorder callback persists the new
  // per-repo order.
  const workspaceDrag = useTabDragReorder<typeof workspaces[number], string>({
    items: visuallyOrderedWorkspaces,
    dataAttr: "sidebarWorkspaceId",
    // Workspaces stack vertically, so the drop midpoint must be Y-axis.
    // Without this, dragging a workspace toward the bottom of its repo
    // group can never produce an "after" placement on the last sibling
    // (the cursor would have to leave the row to cross an X midpoint).
    orientation: "vertical",
    parseId: (raw) => raw,
    getId: (ws) => ws.id,
    getTitle: (ws) => ws.name,
    isSameGroup: (a, b) => a.repository_id === b.repository_id,
    onReorder: (next, draggedId) => {
      const moved = next.find((w) => w.id === draggedId);
      if (!moved) return;
      // Build the persistence sequence from the visible-order ids of the
      // moved repo, then APPEND any siblings in the same repo that the
      // current filter (e.g. "Show archived" off) hides. Without those
      // hidden tail entries, `reorder_workspaces` would leave them at
      // their stale sort_order — when the user toggles archived workspaces
      // back on, the archived rows could land mid-sequence with
      // duplicated/interleaved values (Copilot review of the second push).
      const visibleRepoIds = next
        .filter((w) => w.repository_id === moved.repository_id)
        .map((w) => w.id);
      const visibleSet = new Set(visibleRepoIds);
      const hiddenTailIds = workspaces
        .filter(
          (w) =>
            w.repository_id === moved.repository_id && !visibleSet.has(w.id),
        )
        // Stable order for hidden siblings: preserve their existing
        // sort_order so a later "show archived" toggle keeps them in the
        // same relative position they were in before the drag.
        .sort((a, b) => a.sort_order - b.sort_order)
        .map((w) => w.id);
      const repoIds = [...visibleRepoIds, ...hiddenTailIds];
      const orderIndex = new Map(repoIds.map((id, i) => [id, i]));
      // Optimistic update: rewrite both the array order AND each
      // workspace's `sort_order` for the moved repo. Reordering the array
      // (not just the field) ensures a second drag in this repo runs the
      // hook against the post-drop sequence, not the stale pre-drag one
      // (Codex P2). Workspaces in other repos pass through untouched.
      const movedRepoIdSet = new Set(repoIds);
      const movedRepoUpdated = repoIds
        .map((id, i) => {
          const ws = workspaces.find((w) => w.id === id);
          return ws ? { ...ws, sort_order: i } : null;
        })
        .filter((w): w is (typeof workspaces)[number] => w !== null);
      const replacements = movedRepoUpdated[Symbol.iterator]();
      const optimistic = workspaces.map((w) => {
        if (movedRepoIdSet.has(w.id)) {
          const r = replacements.next();
          return r.done
            ? { ...w, sort_order: orderIndex.get(w.id) ?? w.sort_order }
            : r.value;
        }
        return w;
      });
      setWorkspaces(optimistic);
      markWorkspaceOrderManual(moved.repository_id);      void reorderWorkspaces(moved.repository_id, repoIds).catch((err) =>
        console.error("[Sidebar] Failed to persist workspace order:", err),
      );
    },
  });

  // Rows are memoized and get the same `rowActions` object every render,
  // so a store change in one workspace re-renders only that row. The
  // actions read the latest handlers, drag hook and row order through a
  // ref refreshed after each render, so the object itself never changes.
  const rowDepsRef = useRef({
    selectWorkspace,
    handleRenameSubmit,
    toggleCommandsExpanded,
    handleArchive,
    handleRestore,
    openModal,
    workspaceDrag,
    visuallyOrderedWorkspaces,
  });
  useLayoutEffect(() => {
    rowDepsRef.current = {
      selectWorkspace,
      handleRenameSubmit,
      toggleCommandsExpanded,
      handleArchive,
      handleRestore,
      openModal,
      workspaceDrag,
      visuallyOrderedWorkspaces,
    };
  });

  const [rowActions] = useState<WorkspaceRowActions>(() => ({
    onClick: (wsId, dragEnabled) => {
      const deps = rowDepsRef.current;
      if (dragEnabled && deps.workspaceDrag.justEnded()) return;
      deps.selectWorkspace(wsId);
    },
    onContextMenu: (wsId, x, y) => {
      setRepoContextMenu(null);
      setWorkspaceContextMenu({ workspaceId: wsId, x, y });
    },
    onPointer: (phase, wsId, ev) => {
      const deps = rowDepsRef.current;
      const ws = deps.visuallyOrderedWorkspaces.find((w) => w.id === wsId);
      if (!ws) return;
      const handlers = deps.workspaceDrag.getTabHandlers(ws);
      if (phase === "down") handlers.onPointerDown(ev);
      else if (phase === "move") handlers.onPointerMove(ev);
      else if (phase === "up") handlers.onPointerUp(ev);
      else handlers.onPointerCancel(ev);
    },
    onStartRename: (wsId) => setRenamingWsId(wsId),
    onRenameSubmit: (wsId, value) => {
      void rowDepsRef.current.handleRenameSubmit(wsId, value);
    },
    onRenameCancel: () => setRenamingWsId(null),
    onToggleCommands: (...args) => rowDepsRef.current.toggleCommandsExpanded(...args),
    onArchive: (wsId) => {
      void rowDepsRef.current.handleArchive(wsId);
    },
    onRestore: (wsId) => {
      void rowDepsRef.current.handleRestore(wsId);
    },
    onDelete: (wsId, wsName) =>
      rowDepsRef.current.openModal("deleteWorkspace", { wsId, wsName }),
  }));

  const renderWorkspace: SidebarRowRenderer = (ws, { dragEnabled, jumpNumber, lead, child }) => {
    const dropTarget = dragEnabled ? workspaceDrag.dropTarget : null;
    return (
      <WorkspaceRow
        key={ws.id}
        workspaceId={ws.id}
        selected={selectedWorkspaceId === ws.id}
        dragEnabled={dragEnabled}
        jumpNumber={jumpNumber}
        isDragging={dragEnabled && workspaceDrag.draggingId === ws.id}
        dropPlacement={dropTarget?.id === ws.id ? dropTarget.placement : null}
        renaming={renamingWsId === ws.id}
        commandsExpanded={expandedCommandWorkspaces.has(ws.id)}
        actions={rowActions}
        lead={lead}
        child={child}
      />
    );
  };
  const renderNode = (node: (typeof nodeGroups)[number]["nodes"][number], dragEnabled: boolean) => (
    <SidebarNodeRow
      key={sidebarNodeKey(node)}
      node={node}
      renderRow={renderWorkspace}
      dragEnabled={dragEnabled}
      jumpNumberFor={jumpNumberFor}
    />
  );

  return (
    <div className={styles.sidebar}>
      <div className={styles.header} data-tauri-drag-region>
        <span className={styles.title}>{t("sidebar_title")}</span>
        <div className={styles.headerActions}>
          <button
            className={styles.dashboardBtn}
            onClick={goToDashboard}
            title={t("back_to_dashboard")}
            aria-label={t("back_to_dashboard")}
          >
            <Icon name="dashboard" size={14} />
          </button>
          <SchedulerButton />
          <DocumentsButton />
          <WorkspaceViewMenu />
        </div>
      </div>

      <div className={styles.list}>
        {sidebarGroupBy !== "project" && nodeGroups.map(({ group, nodes, workspaces: bucketWorkspaces }) => {
          if (group.kind === "none") {
            return (
              <div key={group.key} className={styles.statusGroup}>
                {nodes.map((node) => renderNode(node, false))}
              </div>
            );
          }
          const groupKey = group.key;
          const collapsed = statusGroupCollapsed[groupKey];
          const runningCount = bucketWorkspaces.filter((ws) => isAgentBusy(ws.agent_status)).length;
          return (
            <div key={groupKey} className={styles.statusGroup}>
              <div
                className={styles.statusGroupHeader}
                onClick={() => toggleStatusGroupCollapsed(groupKey)}
              >
                <span className={styles.chevron}>{collapsed ? "›" : "⌄"}</span>
                <span className={styles.repoName}>
                  <SidebarGroupLabel group={group} />
                  {runningCount > 0 && (
                    <span
                      className={styles.runningBadge}
                      title={t("repo_running_count", { count: runningCount })}
                    >
                      {runningCount}
                    </span>
                  )}
                  <span className={styles.statusGroupCount}>{bucketWorkspaces.length}</span>
                </span>
              </div>
              {!collapsed && nodes.map((node) => renderNode(node, false))}
            </div>
          );
        })}
        {sidebarGroupBy !== "project" && filteredWorkspaces.length > 0 && (
          <HiddenSleepingLine
            count={countHiddenSleeping(workspaces, sidebarFilter)}
            onShow={showSleeping}
          />
        )}

        {sidebarGroupBy !== "project" && filteredWorkspaces.length === 0 && (() => {
          const localRepos = repositories.filter((r) => !r.remote_connection_id);
          const hasHiddenArchived =
            !sidebarShowArchived &&
            workspaces.some(
              (ws) =>
                !ws.remote_connection_id &&
                ws.status === "Archived" &&
                (sidebarRepoFilter === "all" || sidebarRepoFilter.includes(ws.repository_id))
            );
          const hasHiddenSleeping =
            sidebarHideSleeping &&
            workspaces.some((ws) => !ws.remote_connection_id && ws.sleeping);
          const baseBranchByRepo = baseBranchMap(repositories, defaultBranches);
          const hasHiddenBaseBranch =
            sidebarHideBaseBranch &&
            workspaces.some((ws) => {
              const base = baseBranchByRepo.get(ws.repository_id);
              return !ws.remote_connection_id && !!base && isOnBaseBranch(ws.branch_name, base);
            });
          const repoFilterActive = isRepoFilterActive(sidebarRepoFilter);
          const hasNoWorkspaces = !workspaces.some((ws) => !ws.remote_connection_id);
          const targetRepo = repoFilterActive
            ? localRepos.find((r) => sidebarRepoFilter.includes(r.id) && r.path_valid)
            : localRepos.find((r) => r.path_valid);

          let message: string;
          if (hasHiddenArchived && repoFilterActive) {
            message = t("no_workspaces_archived_for_repo");
          } else if (hasHiddenArchived) {
            message = t("no_workspaces_all_archived");
          } else if (hasNoWorkspaces && localRepos.length === 0) {
            message = t("no_repos");
          } else if (hasNoWorkspaces) {
            message = t("no_workspaces");
          } else if (repoFilterActive) {
            message = t("no_workspaces_repo_filter");
          } else {
            message = t("nothing_to_show");
          }

          return (
            <div className={styles.emptyState}>
              <div className={styles.emptyStateMessage}>{message}</div>
              <div className={styles.emptyStateActions}>
                {hasHiddenArchived && (
                  <button
                    className={styles.emptyStateAction}
                    onClick={() => setSidebarShowArchived(true)}
                  >
                    {t("filter_show_archived")}
                  </button>
                )}
                {hasHiddenSleeping && (
                  <button
                    className={styles.emptyStateAction}
                    onClick={() => setSidebarHideSleeping(false)}
                  >
                    {t("filter_show_sleeping")}
                  </button>
                )}
                {hasHiddenBaseBranch && (
                  <button
                    className={styles.emptyStateAction}
                    onClick={() => setSidebarHideBaseBranch(false)}
                  >
                    {t("filter_show_base_branch")}
                  </button>
                )}
                {repoFilterActive && (
                  <button
                    className={styles.emptyStateAction}
                    onClick={() => setSidebarRepoFilter("all")}
                  >
                    {t("clear_repo_filter")}
                  </button>
                )}
                {hasNoWorkspaces && targetRepo && (
                  <button
                    className={styles.emptyStateAction}
                    onClick={() => handleCreateWorkspace(targetRepo.id)}
                  >
                    {t("new_workspace")}
                  </button>
                )}
              </div>
            </div>
          );
        })()}

        {sidebarGroupBy === "project" && sidebarView.displayedRepos
          .map((repo, repoIdx) => {
          const collapsed = repoCollapsed[repo.id];
          const repoGroup = nodeGroups[repoIdx];
          const repoWorkspaces = repoGroup?.workspaces ?? [];
          // Repo drag targets index every local repo, including ones the
          // project filter hides; repoIdx counts only the displayed ones.
          const dropIdx = localRepoIndex.get(repo.id) ?? repoIdx;
          const runningCount = repoWorkspaces.filter(
            (ws) => isAgentBusy(ws.agent_status)
          ).length;
          const repoJumpNumber = repoIdx < 9 ? repoIdx + 1 : null;
          const repoJumpActionId = repoJumpNumber
            ? (`global.jump-to-project-${repoJumpNumber}` as HotkeyActionId)
            : null;
          const repoJumpLabel = repoJumpNumber
            ? t("jump_to_project", { number: repoJumpNumber }) ?? ""
            : "";
          const jumpTooltip = repoJumpActionId && repoJumpLabel
            ? tooltipForBoundHotkey(
                repoJumpLabel,
                repoJumpActionId,
                keybindings,
                isMac,
              )
            : undefined;

          return (
            <div
              key={repo.id}
              ref={(el) => {
                if (el) repoGroupRefs.current.set(repo.id, el);
                else repoGroupRefs.current.delete(repo.id);
              }}
              className={`${styles.repoGroup} ${draggedRepoId === repo.id ? styles.dragging : ""} ${dropTargetIdx === dropIdx && draggedRepoId && draggedRepoId !== repo.id ? styles.dropTarget : ""}`}
              onPointerDown={(e) => {
                if (e.button !== 0) return;
                // Don't initiate drag from interactive elements (buttons, links).
                const target = e.target as HTMLElement;
                if (target.closest("button, a, input, select")) return;
                const header = target.closest(`.${styles.repoHeader}`);
                if (!header) return;
                // Record start position — don't activate drag until threshold
                dragStartPos.current = { x: e.clientX, y: e.clientY, id: repo.id, pointerId: e.pointerId };
              }}
              onPointerMove={(e) => {
                if (!dragStartPos.current) return;
                if (dragStartPos.current.id !== repo.id) return;

                // Activate drag after threshold
                if (!draggedRepoId) {
                  const dx = e.clientX - dragStartPos.current.x;
                  const dy = e.clientY - dragStartPos.current.y;
                  if (Math.abs(dx) + Math.abs(dy) < DRAG_THRESHOLD) return;
                  e.currentTarget.setPointerCapture(dragStartPos.current.pointerId);
                  setDraggedRepoId(repo.id);
                  didDragRef.current = true;
                  // Prevent text selection while dragging
                  window.getSelection()?.removeAllRanges();
                }
                e.preventDefault();

                // Hit-test: find which repo the pointer is over using midpoint
                const localRepos = repositories.filter((r) => !r.remote_connection_id);
                let targetIdx: number | null = null;
                for (let i = 0; i < localRepos.length; i++) {
                  const el = repoGroupRefs.current.get(localRepos[i].id);
                  if (!el) continue;
                  const rect = el.getBoundingClientRect();
                  const mid = rect.top + rect.height / 2;
                  if (e.clientY < mid) {
                    targetIdx = i;
                    break;
                  }
                  targetIdx = i + 1;
                }
                // Clamp and skip if same position
                if (targetIdx !== null) {
                  const fromIdx = localRepos.findIndex((r) => r.id === repo.id);
                  if (targetIdx === fromIdx || targetIdx === fromIdx + 1) targetIdx = null;
                }
                setDropTargetIdx(targetIdx);
              }}
              onPointerUp={() => {
                const wasActive = draggedRepoId === repo.id;
                if (wasActive && dropTargetIdx !== null) {
                  const localRepos = repositories.filter((r) => !r.remote_connection_id);
                  const fromIdx = localRepos.findIndex((r) => r.id === repo.id);
                  if (fromIdx >= 0) {
                    const reordered = [...localRepos];
                    const [moved] = reordered.splice(fromIdx, 1);
                    const insertIdx = dropTargetIdx > fromIdx ? dropTargetIdx - 1 : dropTargetIdx;
                    reordered.splice(insertIdx, 0, moved);
                    setRepositories([
                      ...reordered,
                      ...repositories.filter((r) => !!r.remote_connection_id),
                    ]);
                    reorderRepositories(reordered.map((r) => r.id)).catch(console.error);
                  }
                }
                dragStartPos.current = null;
                setDraggedRepoId(null);
                setDropTargetIdx(null);
                // Reset didDrag after click fires (click follows pointerup).
                if (didDragRef.current) {
                  requestAnimationFrame(() => { didDragRef.current = false; });
                }
              }}
              onPointerCancel={() => {
                dragStartPos.current = null;
                setDraggedRepoId(null);
                setDropTargetIdx(null);
              }}
              onPointerLeave={() => {
                // Without eager pointer capture, pointerup may not fire if the
                // pointer leaves before the drag threshold. Clear stale state.
                if (!draggedRepoId && dragStartPos.current?.id === repo.id) {
                  dragStartPos.current = null;
                }
              }}
            >
              {draggedRepoId && dropTargetIdx === dropIdx && draggedRepoId !== repo.id && (
                <div className={styles.dropIndicator} />
              )}
              <div
                className={`${styles.repoHeader} ${selectedRepositoryId === repo.id && !selectedWorkspaceId ? styles.repoHeaderSelected : ""}`}
                data-tooltip={jumpTooltip}
                data-tooltip-placement="bottom"
                onClick={() => {
                  if (didDragRef.current) return;
                  // Standard tree-view pattern: header click selects the
                  // project (showing the project-scoped view) and ALWAYS
                  // ensures the group is expanded so the user can see
                  // what's inside. Toggling collapse on every click
                  // (the previous behaviour) was bizarre because clicking
                  // a project to "look at it" hid the very rows the user
                  // wanted to look at. The chevron handles collapse on
                  // its own — see the button below.
                  selectRepository(repo.id);
                  if (collapsed) toggleRepoCollapsed(repo.id);
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  setRepoContextMenu({
                    repoId: repo.id,
                    x: e.clientX,
                    y: e.clientY,
                  });
                }}
              >
                <button
                  type="button"
                  className={styles.chevron}
                  onClick={(e) => {
                    // Stop the parent header click — the chevron is the
                    // dedicated collapse affordance, separate from select.
                    e.stopPropagation();
                    toggleRepoCollapsed(repo.id);
                  }}
                  aria-label={
                    collapsed
                      ? t("expand_repo_aria", { name: repo.name })
                      : t("collapse_repo_aria", { name: repo.name })
                  }
                  aria-expanded={!collapsed}
                >
                  {collapsed ? "›" : "⌄"}
                </button>
                <span className={styles.repoName}>
                  {repo.icon && <RepoIcon icon={repo.icon} className={styles.repoIcon} />}
                  <span className={styles.repoTitle}>{repo.name}</span>
                  {runningCount > 0 && (
                    <span
                      className={styles.runningBadge}
                      title={t("repo_running_count", { count: runningCount })}
                    >
                      {runningCount}
                    </span>
                  )}
                  <RepoAttentionCount repositoryId={repo.id} />
                </span>
                {!repo.path_valid && (
                  <span className={styles.invalidBadge}>!</span>
                )}
                {repo.path_valid ? (
                  <>
                    <button
                      className={styles.iconBtn}
                      onClick={(e) => {
                        e.stopPropagation();
                        handleCreateWorkspace(repo.id);
                      }}
                      title={t("new_workspace")}
                    >
                      +
                    </button>
                    <button
                      className={styles.iconBtn}
                      onClick={(e) => {
                        e.stopPropagation();
                        openSettings(`repo:${repo.id}`);
                      }}
                      title={t("settings")}
                    >
                      <Icon name="settings" size={14} />
                    </button>
                  </>
                ) : (
                  <>
                    <button
                      className={styles.iconBtn}
                      onClick={(e) => {
                        e.stopPropagation();
                        openModal("relinkRepo", {
                          repoId: repo.id,
                          repoName: repo.name,
                        });
                      }}
                      title={t("relink")}
                    >
                      <Icon name="link" size={14} />
                    </button>
                    <button
                      className={styles.iconBtn}
                      onClick={(e) => {
                        e.stopPropagation();
                        openModal("removeRepo", {
                          repoId: repo.id,
                          repoName: repo.name,
                        });
                      }}
                      title={t("remove")}
                    >
                      <Icon name="close" size={14} />
                    </button>
                  </>
                )}
                {repoJumpNumber && (
                  <JumpShortcutBadge number={repoJumpNumber} />
                )}
              </div>

              {!collapsed && repoGroup?.nodes.map((node) => renderNode(node, workspaceDragEnabled))}
              {/* Show loading workspace while creating */}
              {!collapsed && creatingWorkspace && creatingWorkspace.repoId === repo.id && (
                <div className={`${styles.wsItem} ${styles.wsItemLoading}`}>
                  <span className={rowStyles.glyph} aria-hidden="true" />
                  <div className={styles.wsInfo}>
                    <LoadingLabel
                      label={t("creating_workspace")}
                      className={`${styles.wsName} ${styles.wsNamePlaceholder}`}
                    />
                  </div>
                </div>
              )}
              {!collapsed && (
                <HiddenSleepingLine
                  count={countHiddenSleeping(workspaces, sidebarFilter, repo.id)}
                  onShow={showSleeping}
                />
              )}
            </div>
          );
        })}
        {sidebarGroupBy === "project" && draggedRepoId && dropTargetIdx !== null && dropTargetIdx === trailingDropIdx && (
          <div className={styles.dropIndicator} />
        )}

        <RemoteSections />
      </div>

      <UpdateBanner />

      <div className={styles.footer}>
        <button
          className={styles.footerBtn}
          onClick={() => openModal("addRepo")}
          title={t("add_repository")}
        >
          <Icon name="add" size={16} />
        </button>
        <button
          className={styles.footerBtn}
          onClick={() => openModal("addRemote")}
          title={t("add_remote")}
        >
          <Icon name="web" size={16} />
        </button>
        <ShareButton openModal={openModal} />
        <UsageFooterButton className={styles.footerBtn} />
        <HelpMenu
          buttonClassName={styles.footerBtn}
          triggerLabel={t("help_menu_trigger")}
        />
        <button
          className={styles.footerBtn}
          onClick={() => openSettings()}
          {...tooltipAttributes(t("settings"), "global.open-settings", keybindings, isMac)}
          aria-label={t("settings")}
        >
          <Icon name="settings" size={16} />
        </button>
      </div>
      {workspaceDrag.dragGhost && workspaceDrag.draggingId !== null && (
        <TabDragGhost ghost={workspaceDrag.dragGhost} />
      )}
      {repoContextMenu && (
        <ContextMenu
          x={repoContextMenu.x}
          y={repoContextMenu.y}
          items={repoContextMenuItems}
          onClose={() => setRepoContextMenu(null)}
          dataTestId="repo-context-menu"
        />
      )}
      {workspaceContextMenu && workspaceContextMenuItems.length > 0 && (
        <ContextMenu
          x={workspaceContextMenu.x}
          y={workspaceContextMenu.y}
          items={workspaceContextMenuItems}
          onClose={() => setWorkspaceContextMenu(null)}
          dataTestId="workspace-context-menu"
        />
      )}
    </div>
  );
});

function ShareButton({ openModal }: { openModal: (name: string) => void }) {
  const { t } = useTranslation("sidebar");
  const running = useAppStore((s) => s.localServerRunning);
  const setRunning = useAppStore((s) => s.setLocalServerRunning);
  const setConnectionString = useAppStore((s) => s.setLocalServerConnectionString);
  const [loading, setLoading] = useState(false);

  const handleClick = async () => {
    if (running) {
      openModal("share");
      return;
    }

    setLoading(true);
    try {
      const info = await startLocalServer();
      setRunning(true);
      setConnectionString(info.connection_string);
      openModal("share");
    } catch (e) {
      console.error("Failed to start server:", e);
      alert(t("start_server_failed", { error: String(e) }));
    } finally {
      setLoading(false);
    }
  };

  return (
    <button
      className={`${styles.footerBtn}${running ? ` ${styles.shareBtnActive}` : ""}`}
      onClick={handleClick}
      title={running ? t("share_active_title") : t("share_inactive_title")}
      disabled={loading}
    >
      <Icon name="share" size={16} />
    </button>
  );
}
