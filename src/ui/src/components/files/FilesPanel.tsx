import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { FileEntry } from "../../services/tauri";
import { isPendingPlaceholderWorkspace } from "../../utils/workspaceEnvironment";
import {
  getCachedWorkspaceFiles,
  loadWorkspaceFilesCached,
  pruneWorkspaceFilesCache,
} from "../../utils/workspaceFileCache";
import { resolveHotkeyAction } from "../../hotkeys/bindings";
import { isAgentBusy } from "../../utils/agentStatus";
import {
  FILES_AGENT_RUNNING_INTERVAL_MS,
  IDLE_REFRESH_INTERVAL_MS,
  workspaceRefreshPollingAllowed,
} from "../../utils/pollingIntervals";
import type { DiffLayer } from "../../types/diff";
import { FilePathContextMenu } from "./FilePathContextMenu";
import type { FileContextTarget } from "./fileContextMenu";
import { FileTree } from "./FileTree";
import { filterFileEntries } from "./fileTreeFilter";
import { useFilePathActions } from "./useFilePathActions";
import styles from "./FilesPanel.module.css";

export function FilesPanel() {
  const { t } = useTranslation("modals");
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const workspaces = useAppStore((s) => s.workspaces);
  // Optimistic-fork / optimistic-create placeholders have no backing
  // DB row; any `list_workspace_files` against the placeholder id
  // returns "Workspace not found" and we'd render an error banner in
  // the right sidebar during the brief window before the eager-swap.
  // Skip every load / poll path for the duration of the placeholder;
  // the effects re-fire against the real workspace id when
  // `commitPendingFork` / `commitPendingCreate` swaps the selection.
  const isPendingPlaceholder = useAppStore((s) =>
    isPendingPlaceholderWorkspace(s, selectedWorkspaceId),
  );
  const refreshNonce = useAppStore((s) =>
    selectedWorkspaceId
      ? (s.fileTreeRefreshNonceByWorkspace[selectedWorkspaceId] ?? 0)
      : 0,
  );
  // Bumped when a global hotkey (Cmd/Ctrl+T while a file is the active
  // workspace tab) requests "new file at workspace root" — the panel is
  // the inline-editor owner so the request lands here, not in the
  // hotkey handler. We only react when a file tab is actually active so
  // a Cmd+T pressed in chat context (which never bumps this nonce) can't
  // accidentally drop the user into a "create file" flow.
  const newFileNonce = useAppStore((s) =>
    selectedWorkspaceId
      ? (s.requestNewFileNonceByWorkspace[selectedWorkspaceId] ?? 0)
      : 0,
  );
  const openFileTab = useAppStore((s) => s.openFileTab);
  const openDiffTab = useAppStore((s) => s.openDiffTab);
  const setDiffSelectedCommitHash = useAppStore((s) => s.setDiffSelectedCommitHash);
  const setAllFilesDirExpanded = useAppStore((s) => s.setAllFilesDirExpanded);
  const revealFileInTree = useAppStore((s) => s.revealFileInTree);
  const revealActiveFileInTree = useAppStore((s) => s.revealActiveFileInTree);
  const activeFilePath = useAppStore((s) =>
    selectedWorkspaceId
      ? (s.activeFileTabByWorkspace[selectedWorkspaceId] ?? null)
      : null,
  );
  const keybindings = useAppStore((s) => s.keybindings);

  const [entries, setEntries] = useState<FileEntry[]>([]);
  // Files filter: narrows the tree to matching paths and shows their
  // folders expanded, without touching the stored expansion. Cleared on
  // workspace switch.
  const { t: tChat } = useTranslation("chat");
  const [filterQuery, setFilterQuery] = useState("");
  useEffect(() => {
    setFilterQuery("");
  }, [selectedWorkspaceId]);
  const filtered = useMemo(
    () => filterFileEntries(entries, filterQuery),
    [entries, filterQuery],
  );
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [contextMenu, setContextMenu] = useState<{
    target: FileContextTarget;
    x: number;
    y: number;
  } | null>(null);
  const [renamingTarget, setRenamingTarget] = useState<FileContextTarget | null>(
    null,
  );
  const [creatingParentPath, setCreatingParentPath] = useState<string | null>(
    null,
  );
  const [focusRequest, setFocusRequest] = useState(0);
  const loadVersionRef = useRef(0);
  // Dedup guard for the active + idle polling intervals. The version-token
  // above coalesces overlapping responses (latest wins for UI state) but
  // does not prevent overlapping dispatches. On a slow worktree
  // `listWorkspaceFiles` can outlive the polling cadence, in which case
  // unguarded ticks would pile up faster than they drain — the same shape
  // that produced ~195 stuck `git` processes from RightSidebar's diff
  // polling on a divergent nixpkgs fork. Polling ticks consult this counter
  // and skip when any previous load is still in flight; one-shot loads
  // (workspace select, post-stop refresh, refreshNonce-driven reload)
  // always run but bump the counter so a polling tick fired inside their
  // window doesn't double up.
  //
  // A counter (rather than a boolean) is required because overlapping loads
  // are possible across rapid workspace switches or back-to-back
  // `refreshNonce` bumps: switching to workspace B while workspace A's
  // load is still pending kicks off B while A keeps running, and A's
  // earlier-resolving `.finally` would clear a boolean flag while B is
  // still in flight, reopening the polling gate. Decrementing only when
  // each individual call's `finally` runs keeps the gate closed until the
  // last in-flight load drains.
  const loadFilesInFlightCount = useRef(0);
  const prevIsRunning = useRef(false);
  const ws = workspaces.find((w) => w.id === selectedWorkspaceId);
  const isRunning = isAgentBusy(ws?.agent_status);
  const filePathActions = useFilePathActions(selectedWorkspaceId ?? "");
  const refocusExplorer = useCallback(() => {
    setFocusRequest((request) => request + 1);
  }, []);

  const loadFiles = useCallback(
    async (workspaceId: string, expectedRefreshNonce: number, showLoading: boolean) => {
      const version = ++loadVersionRef.current;
      if (showLoading) {
        setLoading(true);
      }
      loadFilesInFlightCount.current += 1;
      try {
        const result = await loadWorkspaceFilesCached(
          workspaceId,
          expectedRefreshNonce,
          { forceRefresh: true },
        );
        if (version !== loadVersionRef.current) return;
        if (useAppStore.getState().selectedWorkspaceId !== workspaceId) return;
        setEntries(result);
        setError(null);
        setLoading(false);
      } catch (e) {
        if (version !== loadVersionRef.current) return;
        if (useAppStore.getState().selectedWorkspaceId !== workspaceId) return;
        setError(String(e));
        if (!showLoading) {
          console.error("Failed to refresh workspace files:", e);
        }
        setLoading(false);
      } finally {
        loadFilesInFlightCount.current -= 1;
      }
    },
    [],
  );

  useEffect(() => {
    pruneWorkspaceFilesCache(new Set(workspaces.map((workspace) => workspace.id)));
  }, [workspaces]);

  useLayoutEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder) {
      // Bumping the version invalidates any in-flight load from the
      // previously-selected workspace so its `.then` can't land here
      // and re-flip `loading` back to true. Pair with an explicit
      // `setLoading(false)` so the panel doesn't get stuck on the
      // spinner if we entered this branch while a load was pending.
      loadVersionRef.current += 1;
      setError(null);
      setEntries([]);
      setLoading(false);
      return;
    }
    const cachedEntries = getCachedWorkspaceFiles(selectedWorkspaceId, refreshNonce);
    setError(null);
    if (cachedEntries) {
      setEntries(cachedEntries);
      setLoading(false);
    } else {
      setEntries([]);
      setLoading(true);
    }
  }, [selectedWorkspaceId, refreshNonce, isPendingPlaceholder]);

  useEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder) return;
    const cachedEntries = getCachedWorkspaceFiles(selectedWorkspaceId, refreshNonce);
    const timer = window.setTimeout(() => {
      void loadFiles(selectedWorkspaceId, refreshNonce, cachedEntries === null);
    }, 0);
    return () => window.clearTimeout(timer);
  }, [selectedWorkspaceId, refreshNonce, loadFiles, isPendingPlaceholder]);

  useEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder || !isRunning) return;
    const interval = setInterval(() => {
      // Skip when a previous load is still in flight — see
      // `loadFilesInFlightCount` declaration above for the pileup rationale.
      if (!workspaceRefreshPollingAllowed()) return;
      if (loadFilesInFlightCount.current > 0) return;
      void loadFiles(selectedWorkspaceId, refreshNonce, false);
    }, FILES_AGENT_RUNNING_INTERVAL_MS);
    return () => clearInterval(interval);
  }, [isRunning, selectedWorkspaceId, refreshNonce, loadFiles, isPendingPlaceholder]);

  useEffect(() => {
    const wasRunning = prevIsRunning.current;
    prevIsRunning.current = isRunning;
    if (!selectedWorkspaceId || isPendingPlaceholder || wasRunning !== true || isRunning) return;

    const timer = setTimeout(() => {
      void loadFiles(selectedWorkspaceId, refreshNonce, false);
    }, 500);
    return () => clearTimeout(timer);
  }, [isRunning, selectedWorkspaceId, refreshNonce, loadFiles, isPendingPlaceholder]);

  // Idle polling: refresh file tree while agent is not running so
  // manually-edited files surface without navigating away. The cadence
  // lives in `utils/pollingIntervals` alongside the diff panel's idle
  // interval so the two stay in lockstep — see that module for the
  // full three-tier rationale.
  useEffect(() => {
    if (!selectedWorkspaceId || isPendingPlaceholder || isRunning) return;
    const interval = setInterval(() => {
      // Skip when a previous load is still in flight — see
      // `loadFilesInFlightCount` declaration above for the pileup rationale.
      if (!workspaceRefreshPollingAllowed()) return;
      if (loadFilesInFlightCount.current > 0) return;
      void loadFiles(selectedWorkspaceId, refreshNonce, false);
    }, IDLE_REFRESH_INTERVAL_MS);
    return () => clearInterval(interval);
  }, [isRunning, selectedWorkspaceId, refreshNonce, loadFiles, isPendingPlaceholder]);

  useEffect(() => {
    if (!selectedWorkspaceId || !activeFilePath || !revealActiveFileInTree) return;
    revealFileInTree(selectedWorkspaceId, activeFilePath);
  }, [
    activeFilePath,
    revealActiveFileInTree,
    revealFileInTree,
    selectedWorkspaceId,
  ]);

  // React to the `requestNewFileAtRoot` nonce: open the inline create
  // editor at the workspace root.
  //
  // The handled-nonce ref is keyed by workspace and seeded at 0 so a
  // bump that landed *before* this panel mounted (e.g. Cmd+T fired
  // while the right sidebar was on Tasks/Changes — the global handler
  // bumps the nonce and switches the tab in the same tick, but
  // FilesPanel only mounts after React commits the tab switch) is
  // still consumed when we mount. A per-instance ref initialized from
  // the current nonce would miss those mounts entirely. The Map keys
  // by workspace so switching to a workspace whose nonce is currently
  // lower than another workspace's last-seen value can't suppress
  // valid bumps either.
  const handledNewFileNonces = useRef<Map<string, number>>(new Map());
  useEffect(() => {
    if (!selectedWorkspaceId) return;
    if (newFileNonce === 0) return;
    const handled = handledNewFileNonces.current.get(selectedWorkspaceId) ?? 0;
    if (newFileNonce === handled) return;
    handledNewFileNonces.current.set(selectedWorkspaceId, newFileNonce);
    setCreatingParentPath("");
    refocusExplorer();
  }, [newFileNonce, selectedWorkspaceId, refocusExplorer]);

  const handleActivateFile = useCallback(
    (path: string) => {
      // With tabs, opening a file is unconditional: either it's already
      // open (we just select it) or it's new (we add the tab). Buffers are
      // preserved across tab switches in the store, so there's no risk of
      // losing unsaved edits on click. The discard-changes prompt now
      // lives on the tab's close button instead.
      if (!selectedWorkspaceId) return;
      openFileTab(selectedWorkspaceId, path);
    },
    [selectedWorkspaceId, openFileTab],
  );

  const handleActivateDiff = useCallback(
    (path: string, layer: DiffLayer | null) => {
      if (!selectedWorkspaceId) return;
      openDiffTab(selectedWorkspaceId, path, layer);
      setDiffSelectedCommitHash(null);
    },
    [selectedWorkspaceId, openDiffTab, setDiffSelectedCommitHash],
  );

  const handlePanelKeyDownCapture = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!selectedWorkspaceId || event.repeat) return;
      const target = event.target as HTMLElement | null;
      const tag = target?.tagName?.toLowerCase();
      if (tag === "input" || tag === "textarea" || target?.isContentEditable) {
        return;
      }
      if (
        resolveHotkeyAction(event.nativeEvent, "file-viewer", keybindings) !==
        "file-viewer.undo-file-operation"
      ) {
        return;
      }
      event.preventDefault();
      event.stopPropagation();
      void filePathActions.undoLastFilePathOperation();
    },
    [filePathActions, keybindings, selectedWorkspaceId],
  );

  if (!selectedWorkspaceId) {
    return <div className={styles.empty}>{t("files_no_workspace")}</div>;
  }

  return (
    <div className={styles.panel} onKeyDownCapture={handlePanelKeyDownCapture}>
      {loading ? (
        <div className={styles.empty}>{t("files_loading")}</div>
      ) : error && entries.length === 0 ? (
        <div className={styles.empty}>{t("files_load_failed", { error })}</div>
      ) : (
        <>
          {error && (
            <div className={styles.refreshError}>{t("files_refresh_failed", { error })}</div>
          )}
          <div className={styles.filter}>
            <input
              type="search"
              className={styles.filterInput}
              value={filterQuery}
              placeholder={tChat("files_filter_placeholder")}
              aria-label={tChat("files_filter_aria")}
              onChange={(e) => setFilterQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape" && filterQuery) {
                  e.preventDefault();
                  e.stopPropagation();
                  setFilterQuery("");
                }
              }}
            />
          </div>
          {filtered && filtered.entries.length === 0 ? (
            <div className={styles.empty}>{tChat("files_filter_no_matches")}</div>
          ) : (
          <FileTree
            workspaceId={selectedWorkspaceId}
            entries={filtered ? filtered.entries : entries}
            expandedOverride={filtered ? filtered.expanded : null}
            activeFilePath={revealActiveFileInTree ? activeFilePath : null}
            onActivateFile={handleActivateFile}
            onActivateDiff={handleActivateDiff}
            onContextMenu={(target, x, y) => setContextMenu({ target, x, y })}
            creatingParentPath={creatingParentPath}
            focusRequest={focusRequest}
            onCreateCommit={async (parentPath, name) => {
              try {
                await filePathActions.createFile(parentPath, name);
                setCreatingParentPath(null);
                refocusExplorer();
                return true;
              } catch (err) {
                console.error("Failed to create file:", err);
                useAppStore.getState().addToast(
                  t("files_create_failed", { error: String(err) }),
                );
                return false;
              }
            }}
            onCreateCancel={() => {
              setCreatingParentPath(null);
              refocusExplorer();
            }}
            renamingPath={renamingTarget?.path ?? null}
            onRenameCommit={async (target, newName) => {
              try {
                await filePathActions.renamePath(target, newName);
                setRenamingTarget(null);
                refocusExplorer();
                return true;
              } catch (err) {
                console.error("Failed to rename file:", err);
                useAppStore.getState().addToast(
                  t("files_rename_failed", { error: String(err) }),
                );
                return false;
              }
            }}
            onRenameCancel={() => {
              setRenamingTarget(null);
              refocusExplorer();
            }}
          />
          )}
        </>
      )}
      {contextMenu && (
        <FilePathContextMenu
          workspaceId={selectedWorkspaceId}
          target={contextMenu.target}
          x={contextMenu.x}
          y={contextMenu.y}
          onCreateFileRequest={(parentPath) => {
            const clean = parentPath.replace(/\/+$/g, "");
            if (clean) {
              setAllFilesDirExpanded(selectedWorkspaceId, `${clean}/`, true);
            }
            setCreatingParentPath(clean);
          }}
          onRenameRequest={(target) => setRenamingTarget(target)}
          onOperationComplete={refocusExplorer}
          onClose={() => setContextMenu(null)}
        />
      )}
    </div>
  );
}
