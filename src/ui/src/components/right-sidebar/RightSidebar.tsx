import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import i18n from "../../i18n";
import { isAgentBusy } from "../../utils/agentStatus";
import {
  DIFF_AGENT_RUNNING_INTERVAL_MS,
  IDLE_REFRESH_INTERVAL_MS,
  workspaceRefreshPollingAllowed,
} from "../../utils/pollingIntervals";
import { Icon } from "../ui";
import { useAppStore, selectActiveSessionId } from "../../stores/useAppStore";
import { isPendingPlaceholderWorkspace } from "../../utils/workspaceEnvironment";
import { useWorkspaceTaskHistory } from "../../hooks/useWorkspaceTaskHistory";
import {
  discardFile,
  discardFiles,
  loadDiffFiles,
  sendRemoteCommand,
  stageFile,
  stageFiles,
  unstageFile,
  unstageFiles,
} from "../../services/tauri";
import type { DiffFilesResult } from "../../services/tauri";
import type { DiffFile } from "../../types/diff";
import {
  AttachmentContextMenu,
  type AttachmentContextMenuItem,
} from "../chat/AttachmentContextMenu";
import { AgentsPanel } from "./AgentsPanel";
import { ChangesPanel } from "./ChangesPanel";
import { PrStatusBanner } from "./PrStatusBanner";
import { FilesPanel } from "../files/FilesPanel";
import {
  DiscardChangesConfirm,
  type DiscardableLayer,
} from "./DiscardChangesConfirm";
import styles from "./RightSidebar.module.css";

interface CachedDiffResult {
  refreshNonce: number;
  result: DiffFilesResult;
}

const MAX_CACHED_WORKSPACES = 20;
const diffResultCache = new Map<string, CachedDiffResult>();

function getCachedDiffResult(
  workspaceId: string,
  refreshNonce: number,
): DiffFilesResult | null {
  const cached = diffResultCache.get(workspaceId);
  if (cached?.refreshNonce !== refreshNonce) return null;
  // Refresh LRU position.
  diffResultCache.delete(workspaceId);
  diffResultCache.set(workspaceId, cached);
  return cached.result;
}

function setCachedDiffResult(
  workspaceId: string,
  refreshNonce: number,
  result: DiffFilesResult,
): void {
  diffResultCache.set(workspaceId, { refreshNonce, result });
  while (diffResultCache.size > MAX_CACHED_WORKSPACES) {
    const oldestKey = diffResultCache.keys().next().value;
    if (!oldestKey) return;
    diffResultCache.delete(oldestKey);
  }
}

function pruneDiffResultCache(activeWorkspaceIds: Set<string>): void {
  for (const workspaceId of diffResultCache.keys()) {
    if (!activeWorkspaceIds.has(workspaceId)) {
      diffResultCache.delete(workspaceId);
    }
  }
}

export const RightSidebar = memo(function RightSidebar() {
  const { t } = useTranslation();
  const { t: tChat } = useTranslation("chat");
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const workspaces = useAppStore((s) => s.workspaces);
  const diffFiles = useAppStore((s) => s.diffFiles);
  const diffStagedFiles = useAppStore((s) => s.diffStagedFiles);
  const diffSelectedFile = useAppStore((s) => s.diffSelectedFile);
  const diffSelectedLayer = useAppStore((s) => s.diffSelectedLayer);
  const diffLoading = useAppStore((s) => s.diffLoading);
  const setDiffFiles = useAppStore((s) => s.setDiffFiles);
  const clearDiffFiles = useAppStore((s) => s.clearDiffFiles);
  const openDiffTab = useAppStore((s) => s.openDiffTab);
  const openFileTab = useAppStore((s) => s.openFileTab);
  const setDiffLoading = useAppStore((s) => s.setDiffLoading);
  const requestFileTreeRefresh = useAppStore((s) => s.requestFileTreeRefresh);
  const refreshNonce = useAppStore((s) =>
    selectedWorkspaceId
      ? (s.fileTreeRefreshNonceByWorkspace[selectedWorkspaceId] ?? 0)
      : 0,
  );
  const commitHistory = useAppStore((s) => s.commitHistory);
  const diffSelectedCommitHash = useAppStore((s) => s.diffSelectedCommitHash);
  const setDiffSelectedCommitHash = useAppStore((s) => s.setDiffSelectedCommitHash);
  const activeTab = useAppStore(
    (s) => s.rightSidebarTabByWorkspace[s.selectedWorkspaceId ?? ""] ?? "files",
  );
  const setRightSidebarTabForWorkspace = useAppStore((s) => s.setRightSidebarTabForWorkspace);
  const setActiveTab = useCallback(
    (tab: "files" | "changes" | "tasks") => {
      if (selectedWorkspaceId) setRightSidebarTabForWorkspace(selectedWorkspaceId, tab);
    },
    [selectedWorkspaceId, setRightSidebarTabForWorkspace],
  );

  const ws = workspaces.find((w) => w.id === selectedWorkspaceId);
  const isRunning = isAgentBusy(ws?.agent_status);
  // Optimistic-fork placeholder selected — backend has no row for this
  // id yet, so every diff/changes/tasks fetch would return "Workspace
  // not found". Gate the load/poll effects so the right sidebar stays
  // quietly empty during the fork instead of flashing error states.
  // Effects re-fire against the real workspace id once
  // `commitPendingFork` swaps the selection.
  const isPendingPlaceholder = useAppStore((s) =>
    isPendingPlaceholderWorkspace(s, selectedWorkspaceId),
  );
  const remoteConnectionId = ws?.remote_connection_id ?? null;
  const worktreePath = ws?.worktree_path ?? null;
  const prevIsRunning = useRef<boolean | undefined>(undefined);
  // Monotonic load token bumped each time a workspace-scoped diff fetch is
  // dispatched. A late response from a previous workspace compares against
  // the current value and bails out so it can't overwrite the new
  // workspace's diff list. Without this, the post-rebase change to keep
  // the file list mounted while reloading (so FileGroup collapse state is
  // preserved) means stale data from workspace A would render until B's
  // fetch resolves.
  const diffLoadVersion = useRef(0);
  // Dedup guard for the two polling intervals. The version-token above is a
  // *coalescing* pattern (latest response wins for UI state); it does not
  // prevent overlapping dispatches. On a slow repo (e.g. nixpkgs where
  // `git merge-base origin/master HEAD` takes ~6s after a fast-forward of
  // upstream/master, exceeding the 3s active polling cadence), unguarded
  // ticks pile up faster than they drain — each tick fans out 4 git
  // invocations on the Rust side and the resulting `git` swarm pegs the
  // machine. The interval ticks consult this counter and skip a tick
  // whenever any previous fetch is still in flight; one-shot loads (initial
  // select, post-stop refresh) always run but still bump the counter so a
  // polling tick that fires inside their window doesn't double up.
  //
  // A counter (rather than a boolean) is required because overlapping loads
  // are possible across workspace switches: switching to workspace B while
  // workspace A's load is still pending starts B's load while A is still
  // running, and A's earlier-resolving `.finally` would open the gate while
  // B is still in flight if the guard were a boolean. Decrementing only
  // when each individual dispatch resolves keeps the gate closed until the
  // last in-flight load drains. Decrement lives in `.finally` so an error
  // path can't permanently wedge the gate.
  const loadDiffInFlightCount = useRef(0);

  const activeSessionId = useAppStore(selectActiveSessionId);
  const taskHistory = useWorkspaceTaskHistory(
    selectedWorkspaceId,
    activeSessionId,
    activeTab === "tasks",
  );
  const taskCount = taskHistory.totalBadgeCount;
  const changesTabVisible = activeTab === "changes";

  // `useWorkspaceTaskHistory` already derives the active session's
  // `current` + `subagents` snapshot (it's the lightweight IO-free
  // half of the hook — only the cross-session history fetch is gated
  // on `historyEnabled`). Reuse that here instead of double-subscribing
  // through `useTaskTrackerWithHistory`, so the auto-switch signal
  // doesn't trigger a redundant derivation on every tool-activity
  // update.
  const hasLiveTasks =
    taskHistory.current.tasks.length > 0 ||
    taskHistory.subagents.length > 0;
  // Auto-switch to Tasks the first time a workspace has live tasks, but
  // only when the user hasn't yet made an explicit tab choice for it.
  // Writing to the per-workspace map via setActiveTab also records the
  // choice, so subsequent visits to the same workspace skip the nudge.
  useEffect(() => {
    if (!selectedWorkspaceId || !hasLiveTasks) return;
    const { rightSidebarTabByWorkspace } = useAppStore.getState();
    if (rightSidebarTabByWorkspace[selectedWorkspaceId] !== undefined) return;
    setActiveTab("tasks");
  }, [selectedWorkspaceId, hasLiveTasks, setActiveTab]);

  // Local-only stage/unstage/discard UI state. None of these git index
  // operations are bridged through the remote server (matches revert_file),
  // so the actions are hidden when the workspace is connected to a remote.
  const [discardTarget, setDiscardTarget] = useState<
    { file: DiffFile; layer: DiscardableLayer } | null
  >(null);
  const [bulkDiscardTarget, setBulkDiscardTarget] = useState<
    { files: DiffFile[]; layer: DiscardableLayer } | null
  >(null);
  const [contextMenu, setContextMenu] = useState<
    { x: number; y: number; file: DiffFile; layer: DiscardableLayer } | null
  >(null);
  // Gates stage/unstage/discard (single + bulk). Hidden when connected to a
  // remote (the server doesn't bridge index ops) or when there's no local
  // worktree to operate against.
  const localGitOpsEnabled = !remoteConnectionId && worktreePath != null;
  // True while a stage/unstage/discard git invocation is awaiting. Disables
  // every action button so rapid clicks can't fire overlapping `git add` /
  // `git restore` calls that would race on `.git/index.lock`.
  const [gitOpInFlight, setGitOpInFlight] = useState(false);

  // Load diff files for either local or remote workspace
  const loadDiff = useCallback(
    async (workspaceId: string) => {
      // Guard: workspace may not be in the list yet during creation/deletion
      const currentWs = useAppStore.getState().workspaces.find((w) => w.id === workspaceId);
      if (!currentWs) return;

      if (remoteConnectionId) {
        const result = (await sendRemoteCommand(
          remoteConnectionId,
          "load_diff_files",
          { workspace_id: workspaceId }
        )) as DiffFilesResult;

        // Validate response shape to prevent runtime errors
        if (
          !result ||
          typeof result !== "object" ||
          !Array.isArray(result.files) ||
          typeof result.merge_base !== "string"
        ) {
          console.error("Invalid diff files response from remote:", result);
          return;
        }

        return result;
      } else {
        return await loadDiffFiles(workspaceId);
      }
    },
    [remoteConnectionId]
  );

  const applyDiffResult = useCallback(
    (result: DiffFilesResult | undefined) => {
      if (result) {
        setDiffFiles(result.files, result.merge_base, result.staged_files, result.commits);
      }
    },
    [setDiffFiles]
  );

  // Two-part staleness guard for in-flight diff fetches:
  //
  //   1. The version-token check catches the case where a *newer* fetch has
  //      since been dispatched (initial load, post-stop refresh, active
  //      poll, idle poll) — the latest one wins.
  //   2. The selectedWorkspaceId getState check catches the case where the
  //      user has switched workspaces but the new workspace's effect has
  //      not yet bumped the version — without this, a late response from
  //      the previous workspace can sneak through and overwrite the new
  //      workspace's diff list.
  //
  // The version ref is bumped synchronously when each fetch is dispatched,
  // but `diffLoadVersion` was originally only consulted by the same effect
  // that dispatched, so prior work to add the second guard only landed on
  // the new idle path. Centralizing the check protects every call site —
  // mirrors how `FilesPanel.loadFiles` guards its own fetches.
  const isDiffResultStillValid = useCallback(
    (workspaceId: string, version: number): boolean =>
      version === diffLoadVersion.current &&
      useAppStore.getState().selectedWorkspaceId === workspaceId,
    [],
  );

  useEffect(() => {
    pruneDiffResultCache(new Set(workspaces.map((workspace) => workspace.id)));
  }, [workspaces]);

  useLayoutEffect(() => {
    if (!selectedWorkspaceId || !changesTabVisible) return;
    if (isPendingPlaceholder) {
      // Placeholder workspace — the backend doesn't have this id yet.
      // Skip the fetch entirely; the effect re-runs when commit swaps
      // selection to the real workspace.
      diffLoadVersion.current += 1;
      clearDiffFiles();
      setDiffLoading(false);
      return;
    }
    const cached = getCachedDiffResult(selectedWorkspaceId, refreshNonce);
    if (cached) {
      applyDiffResult(cached);
      setDiffLoading(false);
    } else {
      clearDiffFiles();
      setDiffLoading(true);
    }
  }, [
    selectedWorkspaceId,
    refreshNonce,
    applyDiffResult,
    clearDiffFiles,
    setDiffLoading,
    isPendingPlaceholder,
    changesTabVisible,
  ]);

  useEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder || !changesTabVisible) return;
    const cached = getCachedDiffResult(selectedWorkspaceId, refreshNonce);
    setDiffLoading(cached === null);
    const version = ++diffLoadVersion.current;
    const workspaceId = selectedWorkspaceId;
    loadDiffInFlightCount.current += 1;
    loadDiff(workspaceId)
      .then((result) => {
        if (!isDiffResultStillValid(workspaceId, version)) return;
        if (result) setCachedDiffResult(workspaceId, refreshNonce, result);
        applyDiffResult(result);
        setDiffLoading(false);
      })
      .catch(() => {
        if (!isDiffResultStillValid(workspaceId, version)) return;
        setDiffLoading(false);
      })
      .finally(() => {
        loadDiffInFlightCount.current -= 1;
      });
  }, [
    selectedWorkspaceId,
    refreshNonce,
    loadDiff,
    applyDiffResult,
    setDiffLoading,
    isDiffResultStillValid,
    isPendingPlaceholder,
    changesTabVisible,
  ]);

  // Live-refresh diff files while agent is running.
  useEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder || !isRunning || !changesTabVisible) return;
    const workspaceId = selectedWorkspaceId;

    const interval = setInterval(() => {
      // Skip this tick if the previous fetch hasn't resolved. Without this,
      // on a slow repo each `git merge-base` outlives the 3s polling
      // cadence and the swarm grows linearly until the machine melts.
      if (!workspaceRefreshPollingAllowed()) return;
      if (loadDiffInFlightCount.current > 0) return;
      const version = ++diffLoadVersion.current;
      loadDiffInFlightCount.current += 1;
      loadDiff(workspaceId)
        .then((result) => {
          if (!isDiffResultStillValid(workspaceId, version)) return;
          if (result) setCachedDiffResult(workspaceId, refreshNonce, result);
          applyDiffResult(result);
        })
        .catch(() => {})
        .finally(() => {
          loadDiffInFlightCount.current -= 1;
        });
    }, DIFF_AGENT_RUNNING_INTERVAL_MS);

    return () => clearInterval(interval);
  }, [
    isRunning,
    selectedWorkspaceId,
    refreshNonce,
    loadDiff,
    applyDiffResult,
    isDiffResultStillValid,
    isPendingPlaceholder,
    changesTabVisible,
  ]);

  // Final refresh when agent stops running (after making changes).
  useEffect(() => {
    const wasRunning = prevIsRunning.current;
    prevIsRunning.current = isRunning;

    if (
      !selectedWorkspaceId ||
      isPendingPlaceholder ||
      !changesTabVisible ||
      wasRunning !== true ||
      isRunning
    ) return;
    const workspaceId = selectedWorkspaceId;

    const timer = setTimeout(() => {
      setDiffLoading(getCachedDiffResult(workspaceId, refreshNonce) === null);
      const version = ++diffLoadVersion.current;
      loadDiffInFlightCount.current += 1;
      loadDiff(workspaceId)
        .then((result) => {
          if (!isDiffResultStillValid(workspaceId, version)) return;
          if (result) setCachedDiffResult(workspaceId, refreshNonce, result);
          applyDiffResult(result);
          setDiffLoading(false);
        })
        .catch((e) => {
          if (!isDiffResultStillValid(workspaceId, version)) return;
          console.error("Failed to refresh diff files:", e);
          setDiffLoading(false);
        })
        .finally(() => {
          loadDiffInFlightCount.current -= 1;
        });
    }, 500);

    return () => clearTimeout(timer);
  }, [
    isRunning,
    selectedWorkspaceId,
    refreshNonce,
    loadDiff,
    applyDiffResult,
    setDiffLoading,
    isDiffResultStillValid,
    isPendingPlaceholder,
    changesTabVisible,
  ]);

  // Idle polling: refresh diff while agent is not running so manually-edited
  // files and external git ops surface without navigating away. The cadence
  // is shared with the Files panel via `utils/pollingIntervals` so the two
  // stay in lockstep.
  useEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder || isRunning || !changesTabVisible) return;
    const workspaceId = selectedWorkspaceId;

    const interval = setInterval(() => {
      // See active-polling effect above: skip tick when previous fetch is
      // still in flight. The 10s idle cadence rarely overlaps in practice,
      // but a concurrent `git fetch` can push merge-base latency past it.
      if (!workspaceRefreshPollingAllowed()) return;
      if (loadDiffInFlightCount.current > 0) return;
      const version = ++diffLoadVersion.current;
      loadDiffInFlightCount.current += 1;
      loadDiff(workspaceId)
        .then((result) => {
          if (!isDiffResultStillValid(workspaceId, version)) return;
          if (result) setCachedDiffResult(workspaceId, refreshNonce, result);
          applyDiffResult(result);
        })
        .catch(() => {})
        .finally(() => {
          loadDiffInFlightCount.current -= 1;
        });
    }, IDLE_REFRESH_INTERVAL_MS);

    return () => clearInterval(interval);
  }, [
    isRunning,
    selectedWorkspaceId,
    refreshNonce,
    loadDiff,
    applyDiffResult,
    isDiffResultStillValid,
    isPendingPlaceholder,
    changesTabVisible,
  ]);

  // Wraps a stage/unstage/discard body so concurrent invocations are blocked
  // (the in-flight flag also dims every action button) and the resulting
  // diff reload is dropped if the user switched workspaces while git was
  // running. Errors propagate so callers can surface them — discard hands
  // them to the confirm modal; fire-and-forget click handlers log them.
  const runIndexOp = useCallback(
    async (op: () => Promise<void>) => {
      if (!worktreePath || !selectedWorkspaceId) return;
      if (gitOpInFlight) return;
      setGitOpInFlight(true);
      try {
        await op();
        const result = await loadDiff(selectedWorkspaceId);
        if (useAppStore.getState().selectedWorkspaceId === selectedWorkspaceId) {
          const nextRefreshNonce =
            (useAppStore.getState().fileTreeRefreshNonceByWorkspace[
              selectedWorkspaceId
            ] ?? 0) + 1;
          if (result) {
            setCachedDiffResult(selectedWorkspaceId, nextRefreshNonce, result);
          }
          applyDiffResult(result);
          requestFileTreeRefresh(selectedWorkspaceId);
        }
      } finally {
        setGitOpInFlight(false);
      }
    },
    [
      worktreePath,
      selectedWorkspaceId,
      loadDiff,
      applyDiffResult,
      requestFileTreeRefresh,
      gitOpInFlight,
    ],
  );

  // Clear the diff selection when the currently-selected row is about to
  // move between layers (stage/unstage) or disappear (discard). Without
  // this, `diffSelectedLayer` keeps pointing at the now-empty old layer,
  // which leaves the sidebar with no highlighted row and the diff viewer
  // showing stale content.
  const clearSelectionIfAffected = useCallback((paths: string[]) => {
    if (paths.length === 0) return;
    const state = useAppStore.getState();
    const selected = state.diffSelectedFile;
    if (selected && paths.includes(selected)) {
      state.setDiffSelectedFile(null);
    }
  }, []);

  const performStage = useCallback(
    (filePath: string) =>
      runIndexOp(async () => {
        clearSelectionIfAffected([filePath]);
        await stageFile(worktreePath!, filePath);
      }),
    [runIndexOp, clearSelectionIfAffected, worktreePath],
  );

  const performUnstage = useCallback(
    (filePath: string) =>
      runIndexOp(async () => {
        clearSelectionIfAffected([filePath]);
        await unstageFile(worktreePath!, filePath);
      }),
    [runIndexOp, clearSelectionIfAffected, worktreePath],
  );

  const performStageAll = useCallback(
    (files: DiffFile[]) =>
      runIndexOp(async () => {
        if (files.length === 0) return;
        const paths = files.map((f) => f.path);
        clearSelectionIfAffected(paths);
        // One git invocation with all paths — parallel `git add`s race on
        // `.git/index.lock` and would fail.
        await stageFiles(worktreePath!, paths);
      }),
    [runIndexOp, clearSelectionIfAffected, worktreePath],
  );

  const performUnstageAll = useCallback(
    (files: DiffFile[]) =>
      runIndexOp(async () => {
        if (files.length === 0) return;
        const paths = files.map((f) => f.path);
        clearSelectionIfAffected(paths);
        await unstageFiles(worktreePath!, paths);
      }),
    [runIndexOp, clearSelectionIfAffected, worktreePath],
  );

  const performBulkDiscard = useCallback(
    (files: DiffFile[], layer: DiscardableLayer) =>
      runIndexOp(async () => {
        if (files.length === 0) return;
        const isUntracked = layer === "untracked";
        const paths = files.map((f) => f.path);
        clearSelectionIfAffected(paths);
        await discardFiles(
          worktreePath!,
          isUntracked ? [] : paths,
          isUntracked ? paths : [],
        );
      }),
    [runIndexOp, clearSelectionIfAffected, worktreePath],
  );

  const performDiscard = useCallback(
    (filePath: string, layer: DiscardableLayer) =>
      runIndexOp(async () => {
        clearSelectionIfAffected([filePath]);
        await discardFile(worktreePath!, filePath, layer === "untracked");
      }),
    [runIndexOp, clearSelectionIfAffected, worktreePath],
  );

  return (
    <div className={styles.panel}>
      <PrStatusBanner />
      <div className={styles.tabBar} data-tauri-drag-region>
        <button
          className={`${styles.tab} ${activeTab === "files" ? styles.tabActive : ""}`}
          onClick={() => setActiveTab("files")}
        >
          {t("rs_tab_files")}
        </button>
        <button
          className={`${styles.tab} ${activeTab === "changes" ? styles.tabActive : ""}`}
          onClick={() => setActiveTab("changes")}
        >
          {t("rs_tab_changes")}
          {diffFiles.length > 0 && (
            <span className={styles.tabBadge}>{diffFiles.length}</span>
          )}
        </button>
        <button
          className={`${styles.tab} ${activeTab === "tasks" ? styles.tabActive : ""}`}
          onClick={() => setActiveTab("tasks")}
        >
          {/* Labelled "Agents"; the stored tab id stays `tasks`. */}
          {tChat("rail_tab_agents")}
          {taskCount > 0 && (
            <span className={styles.tabBadge}>{taskCount}</span>
          )}
        </button>
      </div>

      {activeTab === "files" && <FilesPanel />}

      {activeTab === "changes" && (
        <ChangesPanel
          workspaceId={selectedWorkspaceId}
          diffFiles={diffFiles}
          diffStagedFiles={diffStagedFiles}
          diffLoading={diffLoading}
          commitHistory={commitHistory}
          diffSelectedFile={diffSelectedFile}
          diffSelectedLayer={diffSelectedLayer}
          diffSelectedCommitHash={diffSelectedCommitHash}
          localGitOpsEnabled={localGitOpsEnabled}
          gitOpInFlight={gitOpInFlight}
          onOpenDiff={(path, layer) => {
            if (selectedWorkspaceId) {
              openDiffTab(selectedWorkspaceId, path, layer);
              setDiffSelectedCommitHash(null);
            }
          }}
          onOpenCommitFile={(file, commitHash) => {
            if (selectedWorkspaceId) {
              openDiffTab(selectedWorkspaceId, file.path, "committed");
              setDiffSelectedCommitHash(commitHash);
            }
          }}
          onOpenFile={(path) => {
            if (selectedWorkspaceId) openFileTab(selectedWorkspaceId, path);
          }}
          onStage={(path) => {
            performStage(path).catch((err) => {
              console.error("Failed to stage file:", err);
            });
          }}
          onUnstage={(path) => {
            performUnstage(path).catch((err) => {
              console.error("Failed to unstage file:", err);
            });
          }}
          onStageAll={(files) => {
            performStageAll(files).catch((err) => {
              console.error("Failed to stage all files:", err);
            });
          }}
          onUnstageAll={(files) => {
            performUnstageAll(files).catch((err) => {
              console.error("Failed to unstage all files:", err);
            });
          }}
          onRequestDiscard={(file, layer) => setDiscardTarget({ file, layer })}
          onRequestBulkDiscard={(files, layer) => setBulkDiscardTarget({ files, layer })}
          onDiscardContextMenu={(x, y, file, layer) =>
            setContextMenu({ x, y, file, layer })
          }
        />
      )}

      {activeTab === "tasks" && (
        selectedWorkspaceId
          ? <AgentsPanel workspaceId={selectedWorkspaceId} taskHistory={taskHistory} />
          : <div className={styles.list}><div className={styles.empty}>{t("rs_no_workspace")}</div></div>
      )}

      {contextMenu && (
        <AttachmentContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          items={buildDiscardMenuItems(contextMenu.layer, () => {
            setDiscardTarget({ file: contextMenu.file, layer: contextMenu.layer });
          })}
          onClose={() => setContextMenu(null)}
        />
      )}

      {discardTarget && (
        <DiscardChangesConfirm
          filePath={discardTarget.file.path}
          layer={discardTarget.layer}
          onConfirm={() => performDiscard(discardTarget.file.path, discardTarget.layer)}
          onClose={() => setDiscardTarget(null)}
        />
      )}

      {bulkDiscardTarget && (
        <DiscardChangesConfirm
          bulkCount={bulkDiscardTarget.files.length}
          layer={bulkDiscardTarget.layer}
          onConfirm={() =>
            performBulkDiscard(bulkDiscardTarget.files, bulkDiscardTarget.layer)
          }
          onClose={() => setBulkDiscardTarget(null)}
        />
      )}
    </div>
  );
});

function buildDiscardMenuItems(
  layer: DiscardableLayer,
  onDiscard: () => void,
): AttachmentContextMenuItem[] {
  const isUntracked = layer === "untracked";
  return [
    {
      label: isUntracked ? i18n.t("rs_delete_file_menu") : i18n.t("rs_discard_changes_menu"),
      icon: isUntracked ? <Icon name="delete" size={14} /> : <Icon name="undo" size={14} />,
      onSelect: onDiscard,
    },
  ];
}
