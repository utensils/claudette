import { useCallback, useEffect, useRef, useState } from "react";
import {
  selectActiveFileTabPath,
  useAppStore,
} from "../../stores/useAppStore";
import { selectTerminalViewActive } from "../../stores/slices/terminalSlice";
import { Sidebar } from "../sidebar/Sidebar";
import { AllowCodeRequestDialog } from "./AllowCodeRequestDialog";
import { UntrustedCodeBanner } from "./UntrustedCodeBanner";
import { ChatPanel } from "../chat/ChatPanel";
import { FactoryWorkspaceFrame } from "../factory/FactoryWorkspaceFrame";
import { DiffViewer } from "../diff/DiffViewer";
import { FileViewer } from "../file-viewer/FileViewer";
import { TerminalView } from "../terminal/TerminalView";
import { RightSidebar } from "../right-sidebar/RightSidebar";
import { TitleBarSidebarToggle } from "../shared/PanelToggles";
import { FuzzyFinder } from "../fuzzy-finder/FuzzyFinder";
import { CommandPalette } from "../command-palette/CommandPalette";
import { Dashboard } from "./Dashboard";
import { ModalRouter } from "../modals/ModalRouter";
import { SettingsPage } from "../settings/SettingsPage";
import { SchedulerPage } from "../scheduler/SchedulerPage";
import { DocumentsLibrary } from "../documents/library/DocumentsLibrary";
import { DocumentPane } from "../documents/pane/DocumentPane";
import { ClaudetteChatView } from "../app-chat/ClaudetteChatView";
import { WorkflowsView } from "../workflows/page/WorkflowsView";
import { ClaudetteChatDrawer } from "../app-chat/ClaudetteChatDrawer";
import { renderDocumentSelectionBar } from "../chat/documents/DocumentSelectionBar";
import { handleDocumentChoice } from "../chat/documents/chooseFromDocument";
import { ResizeHandle } from "./ResizeHandle";
import { ToastContainer } from "./Toast";
import { AppTooltip } from "../shared/AppTooltip";
import { useSubagentRunSync } from "../../hooks/useSubagentRunSync";
import { useFactorySync } from "../../hooks/useFactorySync";
import { useAgentStream } from "../../hooks/useAgentStream";
import { useWorkflowActivityStatus } from "../../hooks/useWorkflowActivityStatus";
import { useKeyboardShortcuts } from "../../hooks/useKeyboardShortcuts";
import { useBranchRefresh } from "../../hooks/useBranchRefresh";
import { useAutoUpdater } from "../../hooks/useAutoUpdater";
import { useWorkspaceFileWatcher } from "../../hooks/useWorkspaceFileWatcher";
import { useWorkspaceEnvironmentPreparation } from "../../hooks/useWorkspaceEnvironmentPreparation";
import { useQueuedMessageAutoDispatch } from "../../hooks/useQueuedMessageAutoDispatch";
import { useWorkspaceTurns } from "../chat/bots/workspaceTurn";
import { useDocumentsSync } from "../../hooks/useDocumentsSync";
import { useWindowWork } from "../../hooks/useWindowWork";
import { useActiveWorkflowRuns } from "../workflows/run/useActiveWorkflowRuns";
import { useAppChatStream } from "../../hooks/useAppChatStream";
import styles from "./AppLayout.module.css";

export function AppLayout() {
  const sidebarVisible = useAppStore((s) => s.sidebarVisible);
  const sidebarWidth = useAppStore((s) => s.sidebarWidth);
  const setSidebarWidth = useAppStore((s) => s.setSidebarWidth);
  const rightSidebarVisible = useAppStore((s) => s.rightSidebarVisible);
  const rightSidebarWidth = useAppStore((s) => s.rightSidebarWidth);
  const setRightSidebarWidth = useAppStore((s) => s.setRightSidebarWidth);
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const diffSelectedFile = useAppStore((s) => s.diffSelectedFile);
  const allFilesOpenedFile = useAppStore(selectActiveFileTabPath);
  const terminalViewActive = useAppStore(selectTerminalViewActive);
  const activeTerminalTabId = useAppStore((s) =>
    s.selectedWorkspaceId ? (s.activeTerminalTabId[s.selectedWorkspaceId] ?? null) : null,
  );
  const settingsOpen = useAppStore((s) => s.settingsOpen);
  const schedulerOpen = useAppStore((s) => s.schedulerOpen);
  const documentsOpen = useAppStore((s) => s.documentsOpen);
  const claudetteChatOpen = useAppStore((s) => s.claudetteChatOpen);
  const workflowsOpen = useAppStore((s) => s.workflowsOpen);
  const workflowsEditing = useAppStore((s) => s.workflowsEditing);
  const claudetteChatDrawerOpen = useAppStore((s) => s.claudetteChatDrawerOpen);
  const documentPane = useAppStore((s) => s.documentPane);
  const fuzzyFinderOpen = useAppStore((s) => s.fuzzyFinderOpen);
  const commandPaletteOpen = useAppStore((s) => s.commandPaletteOpen);

  useAgentStream();
  useSubagentRunSync();
  useFactorySync();
  useWorkflowActivityStatus();
  useKeyboardShortcuts();
  useBranchRefresh();
  useAutoUpdater();
  useWorkspaceFileWatcher();
  useWorkspaceEnvironmentPreparation();
  useWorkspaceTurns();
  useQueuedMessageAutoDispatch();
  useDocumentsSync();
  useAppChatStream();
  useWindowWork();
  useActiveWorkflowRuns();


  // Main-pane priority: an explicitly opened file from the Files tree
  // takes precedence over a diff selection, a diff selection over a
  // selected terminal tab, and a terminal tab over the chat view. Selecting
  // a tab in the shared tab strip releases the higher-priority selections
  // (`clearActiveFileTab`, the slices' terminal-view handling) so the tab
  // the user picked is what shows.
  const showFileViewer = allFilesOpenedFile !== null;
  const showDiff = !showFileViewer && diffSelectedFile !== null;
  const showTerminal =
    !showFileViewer && !showDiff && terminalViewActive && activeTerminalTabId !== null;
  const terminalVisible = !schedulerOpen && !documentsOpen && !workflowsOpen && !claudetteChatOpen && selectedWorkspaceId !== null && showTerminal;

  // Ref for the .main flex container — CSS variables are set here.
  const mainRef = useRef<HTMLDivElement>(null);

  // Sync Zustand dimensions → CSS variables on mount, visibility toggles,
  // and workspace switches. During drag, ResizeHandle writes CSS vars
  // directly; this effect only runs for non-drag state changes.
  useEffect(() => {
    const el = mainRef.current;
    if (!el) return;
    el.style.setProperty("--sidebar-w", `${sidebarWidth}px`);
    el.style.setProperty("--right-sidebar-w", `${rightSidebarWidth}px`);
  }, [sidebarWidth, rightSidebarWidth, sidebarVisible, rightSidebarVisible]);

  const handleLeftResizeEnd = useCallback((finalWidth: number) => {
    setSidebarWidth(finalWidth);
  }, [setSidebarWidth]);

  const handleRightResizeEnd = useCallback((finalWidth: number) => {
    setRightSidebarWidth(finalWidth);
  }, [setRightSidebarWidth]);

  // Lazy-mount SettingsPage: defer initial mount until the user first opens
  // settings, then keep it mounted so subsequent toggles are instant.
  const [settingsMounted, setSettingsMounted] = useState(false);
  useEffect(() => {
    if (settingsOpen && !settingsMounted) setSettingsMounted(true);
  }, [settingsOpen, settingsMounted]);

  const isMac = typeof navigator !== "undefined" && navigator.platform.startsWith("Mac");

  return (
    <div className={styles.container} {...(isMac ? { "data-platform": "mac" } : {})}>
      <div className={styles.main} ref={mainRef}>
        {/*
          Settings is lazy-mounted on first open, then kept alive so
          subsequent toggles are instant.  The workspace subtree is
          ALWAYS mounted.  We swap visibility via CSS display:none so
          opening settings never unmounts the workspace tree —
          unmounting would destroy xterm instances and kill PTY children
          (same rationale as the always-mounted terminal view below).
        */}
        {settingsMounted && (
          <div className={`${styles.viewPanel} ${settingsOpen ? "" : styles.hidden}`}>
            <SettingsPage />
          </div>
        )}
        <div className={`${styles.viewPanel} ${settingsOpen ? styles.hidden : ""}`}>
          <TitleBarSidebarToggle />
          <div
            className={`${styles.sidebar} ${sidebarVisible ? "" : styles.sidebarHidden}`}
            aria-hidden={!sidebarVisible}
          >
            <div className={styles.sidebarContent}>
              <Sidebar />
            </div>
          </div>
          {sidebarVisible && (
            <ResizeHandle
              direction="horizontal"
              targetRef={mainRef}
              cssVar="--sidebar-w"
              min={150}
              max={600}
              onResizeEnd={handleLeftResizeEnd}
            />
          )}
          <div className={styles.center}>
            <div className={styles.content}>
              {/* The Loops and Schedules view replaces the workspace/dashboard
                  content but, like the Dashboard, keeps the sidebar +
                  PanelHeader + panel toggle chrome in place. */}
              {schedulerOpen ? (
                <SchedulerPage />
              ) : documentsOpen ? (
                <DocumentsLibrary />
              ) : claudetteChatOpen ? (
                <ClaudetteChatView />
              ) : workflowsOpen ? (
                null
              ) : selectedWorkspaceId ? (
                <>
                  <div
                    className={`${styles.contentPanel} ${
                      showFileViewer ? "" : styles.contentPanelHidden
                    }`}
                    aria-hidden={!showFileViewer}
                  >
                    {showFileViewer && <FileViewer />}
                  </div>
                  <div
                    className={`${styles.contentPanel} ${
                      showDiff ? "" : styles.contentPanelHidden
                    }`}
                    aria-hidden={!showDiff}
                  >
                    {showDiff && <DiffViewer />}
                  </div>
                  <div
                    className={`${styles.contentPanel} ${
                      !showFileViewer && !showDiff && !showTerminal
                        ? ""
                        : styles.contentPanelHidden
                    }`}
                    aria-hidden={showFileViewer || showDiff || showTerminal}
                  >
                    <FactoryWorkspaceFrame>
                      <ChatPanel />
                    </FactoryWorkspaceFrame>
                  </div>
                </>
              ) : (
                <Dashboard />
              )}
              <WorkflowsView open={workflowsOpen} keep={workflowsEditing} />
              {/*
                The terminal view sits outside the ternary above so it stays
                mounted on the dashboard, in the scheduler and with no
                workspace selected: TerminalPanel owns every live xterm/PTY
                across workspaces, and unmounting it would dispose them and
                kill their shells. Visibility is CSS only.
              */}
              <div
                className={`${styles.contentPanel} ${
                  terminalVisible ? "" : styles.contentPanelHidden
                }`}
                aria-hidden={!terminalVisible}
                data-testid="terminal-view"
              >
                <TerminalView workspaceId={schedulerOpen || claudetteChatOpen ? null : selectedWorkspaceId} />
              </div>
            </div>
            {!schedulerOpen && !documentsOpen && !workflowsOpen && !claudetteChatOpen && selectedWorkspaceId && (
              <UntrustedCodeBanner key={selectedWorkspaceId} workspaceId={selectedWorkspaceId} />
            )}
          </div>
          {!schedulerOpen && !documentsOpen && !workflowsOpen && !claudetteChatOpen && selectedWorkspaceId && documentPane && (
            <DocumentPane
              pane={documentPane}
              renderSelectionActions={renderDocumentSelectionBar}
              onChoice={handleDocumentChoice}
            />
          )}
          {!schedulerOpen && !documentsOpen && !workflowsOpen && !claudetteChatOpen && selectedWorkspaceId && (
            <>
              {rightSidebarVisible && (
                <ResizeHandle
                  direction="horizontal"
                  targetRef={mainRef}
                  cssVar="--right-sidebar-w"
                  min={150}
                  max={600}
                  invert
                  onResizeEnd={handleRightResizeEnd}
                />
              )}
              <div
                className={`${styles.rightSidebar} ${rightSidebarVisible ? "" : styles.rightSidebarHidden}`}
                aria-hidden={!rightSidebarVisible}
              >
                <div className={styles.rightSidebarContent}>
                  <RightSidebar />
                </div>
              </div>
            </>
          )}
        </div>
      </div>
      <ModalRouter />
      <AllowCodeRequestDialog />
      {claudetteChatDrawerOpen && <ClaudetteChatDrawer />}
      {fuzzyFinderOpen && <FuzzyFinder />}
      {commandPaletteOpen && <CommandPalette />}
      <ToastContainer />
      <AppTooltip />
    </div>
  );
}
