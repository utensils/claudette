import { createAppChatSlice, type AppChatSlice } from "./slices/appChatSlice";
import { createWorkflowsSlice, type WorkflowsSlice } from "./slices/workflowsSlice";
import { createUnsavedEditorsSlice, type UnsavedEditorsSlice } from "./slices/unsavedEditorsSlice";
import { createWorkflowStartSlice, type WorkflowStartSlice } from "./slices/workflowStartSlice";
import { createSubagentControlsSlice, type SubagentControlsSlice } from "./slices/subagentControlsSlice";
import { createSubagentRunsSlice, type SubagentRunsSlice } from "./slices/subagentRunsSlice";
import { createLiveAgentTasksSlice, type LiveAgentTasksSlice } from "./slices/liveAgentTasksSlice";
import {
  createReviewLaunchSlice,
  type ReviewLaunchSlice,
} from "./slices/reviewLaunchSlice";
import { createChildProcessesSlice, type ChildProcessesSlice } from "./slices/childProcessesSlice";
import { createChildRunsSlice, type ChildRunsSlice } from "./slices/childRunsSlice";
import { createDocumentsSlice, type DocumentsSlice } from "./slices/documentsSlice";
import {
  createComposerDocRefsSlice,
  type ComposerDocRefsSlice,
} from "./slices/composerDocRefsSlice";
import { createBotsSlice, type BotsSlice } from "./slices/botsSlice";
import { createComposerDraftSlice, type ComposerDraftSlice } from "./slices/composerDraftSlice";
import {
  createComposerPastedTextSlice,
  type ComposerPastedTextSlice,
} from "./slices/composerPastedTextSlice";
import { create } from "zustand";
import { setRemoteRoutingResolver } from "../services/tauri/remoteRouting";
import {
  createAgentInteractionSlice,
  type AgentApproval,
  type AgentApprovalDetail,
  type AgentApprovalKind,
  type AgentInteractionSlice,
  type AgentQuestion,
  type AgentQuestionItem,
  type ChatSearchState,
  type PlanApproval,
  type QueuedMessage,
} from "./slices/agentInteractionSlice";
import {
  createChatSessionsSlice,
  type ChatSessionsSlice,
} from "./slices/chatSessionsSlice";
import {
  createChatSlice,
  type ChatSlice,
  type AgentToolCall,
  type CompletedTurn,
  type ToolActivity,
  type TurnUsage,
} from "./slices/chatSlice";
import {
  createCheckpointsSlice,
  type CheckpointsSlice,
} from "./slices/checkpointsSlice";
import { createDiffSlice, type DiffSlice } from "./slices/diffSlice";
import { createFactorySlice, type FactorySlice } from "./slices/factorySlice";
import {
  createFileTreeSlice,
  type FileTreeSlice,
} from "./slices/fileTreeSlice";
import {
  createNotificationsSlice,
  type NotificationsSlice,
} from "./slices/notificationsSlice";
import {
  createPermissionsSlice,
  type PermissionLevel,
  type PermissionsSlice,
} from "./slices/permissionsSlice";
import {
  createRepositoriesSlice,
  type RepositoriesSlice,
} from "./slices/repositoriesSlice";
import { createRemoteSlice, type RemoteSlice } from "./slices/remoteSlice";
import { createRelaySlice, type RelaySlice } from "./slices/relaySlice";
import {
  createReceivedDocumentsSlice,
  type ReceivedDocumentsSlice,
} from "./slices/receivedDocumentsSlice";
import { createPresenceSlice, type PresenceSlice } from "./slices/presenceSlice";
import { createScmSlice, type ScmSlice } from "./slices/scmSlice";
import {
  createPinnedPromptsSlice,
  type PinnedPromptsSlice,
} from "./slices/pinnedPromptsSlice";
import {
  createPendingChatPromptsSlice,
  type PendingChatPromptsSlice,
} from "./slices/pendingChatPromptsSlice";
import {
  createSchedulingSlice,
  type SchedulingSlice,
} from "./slices/schedulingSlice";
import {
  createClaudeAccountsSlice,
  type ClaudeAccountsSlice,
} from "./slices/claudeAccountsSlice";
import {
  createSessionDirsSlice,
  type SessionDirsSlice,
} from "./slices/sessionDirsSlice";
import {
  createSettingsSlice,
  type SettingsSlice,
} from "./slices/settingsSlice";
import { createSystemSlice, type SystemSlice } from "./slices/systemSlice";
import {
  createTabOrderSlice,
  type TabOrderSlice,
} from "./slices/tabOrderSlice";
import {
  createTerminalSlice,
  type TerminalSlice,
} from "./slices/terminalSlice";
import { createToolbarSlice, type ToolbarSlice } from "./slices/toolbarSlice";
import { createUiSlice, type UiSlice } from "./slices/uiSlice";
import {
  createWorkspacesSlice,
  type WorkspacesSlice,
} from "./slices/workspacesSlice";
import {
  createWorkspaceClaudeFlagsSlice,
  type WorkspaceClaudeFlagsSlice,
} from "./slices/workspaceClaudeFlagsSlice";

export type {
  AgentApproval,
  AgentApprovalDetail,
  AgentApprovalKind,
  AgentQuestion,
  AgentQuestionItem,
  AgentToolCall,
  ChatSearchState,
  CompletedTurn,
  PermissionLevel,
  PlanApproval,
  QueuedMessage,
  ToolActivity,
  TurnUsage,
};

export type AppState = RepositoriesSlice &
  WorkspacesSlice &
  ChatSessionsSlice &
  ChatSlice &
  AppChatSlice &
  WorkflowsSlice &
  UnsavedEditorsSlice &
  WorkflowStartSlice &
  SubagentControlsSlice &
  SubagentRunsSlice &
  LiveAgentTasksSlice &
  ChildProcessesSlice &
  ChildRunsSlice &
  DocumentsSlice &
  ComposerDocRefsSlice &
  BotsSlice &
  ComposerDraftSlice &
  ComposerPastedTextSlice &
  AgentInteractionSlice &
  CheckpointsSlice &
  NotificationsSlice &
  ToolbarSlice &
  PermissionsSlice &
  DiffSlice &
  FileTreeSlice &
  TerminalSlice &
  ScmSlice &
  UiSlice &
  PinnedPromptsSlice &
  PendingChatPromptsSlice &
  SchedulingSlice &
  FactorySlice &
  SessionDirsSlice &
  ClaudeAccountsSlice &
  SettingsSlice &
  RemoteSlice &
  RelaySlice &
  ReceivedDocumentsSlice &
  PresenceSlice &
  SystemSlice &
  TabOrderSlice &
  WorkspaceClaudeFlagsSlice &
  ReviewLaunchSlice;

export const useAppStore = create<AppState>()((...a) => ({
  ...createRepositoriesSlice(...a),
  ...createWorkspacesSlice(...a),
  ...createChatSessionsSlice(...a),
  ...createChatSlice(...a),
  ...createAppChatSlice(...a),
  ...createWorkflowsSlice(...a),
  ...createUnsavedEditorsSlice(...a),
  ...createWorkflowStartSlice(...a),
  ...createSubagentControlsSlice(...a),
  ...createSubagentRunsSlice(...a),
  ...createLiveAgentTasksSlice(...a),
  ...createChildProcessesSlice(...a),
  ...createChildRunsSlice(...a),
  ...createDocumentsSlice(...a),
  ...createComposerDocRefsSlice(...a),
  ...createBotsSlice(...a),
  ...createComposerDraftSlice(...a),
  ...createComposerPastedTextSlice(...a),
  ...createAgentInteractionSlice(...a),
  ...createCheckpointsSlice(...a),
  ...createNotificationsSlice(...a),
  ...createToolbarSlice(...a),
  ...createPermissionsSlice(...a),
  ...createDiffSlice(...a),
  ...createFileTreeSlice(...a),
  ...createTerminalSlice(...a),
  ...createScmSlice(...a),
  ...createUiSlice(...a),
  ...createPinnedPromptsSlice(...a),
  ...createPendingChatPromptsSlice(...a),
  ...createSchedulingSlice(...a),
  ...createFactorySlice(...a),
  ...createSessionDirsSlice(...a),
  ...createClaudeAccountsSlice(...a),
  ...createSettingsSlice(...a),
  ...createRemoteSlice(...a),
  ...createRelaySlice(...a),
  ...createReceivedDocumentsSlice(...a),
  ...createPresenceSlice(...a),
  ...createSystemSlice(...a),
  ...createTabOrderSlice(...a),
  ...createWorkspaceClaudeFlagsSlice(...a),
  ...createReviewLaunchSlice(...a),
}));

/**
 * Returns the session id currently selected inside the active workspace.
 * Null when no workspace is selected or when that workspace has no active
 * session yet (e.g. the sessions list is still loading).
 */
export const selectActiveSessionId = (s: AppState): string | null => {
  const wsId = s.selectedWorkspaceId;
  if (!wsId) return null;
  return s.selectedSessionIdByWorkspaceId[wsId] ?? null;
};

/**
 * Returns the path of the file tab currently active in the active workspace,
 * or `null` if no file tab is active there. AppLayout uses this to decide
 * whether to render the FileViewer.
 */
export const selectActiveFileTabPath = (s: AppState): string | null => {
  const wsId = s.selectedWorkspaceId;
  if (!wsId) return null;
  return s.activeFileTabByWorkspace[wsId] ?? null;
};

// Let service wrappers route calls for remote workspaces / sessions to the
// paired server without importing the store (which would be a cycle).
setRemoteRoutingResolver({
  connectionForWorkspace: (workspaceId) =>
    useAppStore.getState().workspaces.find((w) => w.id === workspaceId)
      ?.remote_connection_id ?? null,
  connectionForSession: (sessionId) => {
    const state = useAppStore.getState();
    for (const [workspaceId, sessions] of Object.entries(
      state.sessionsByWorkspace,
    )) {
      if (sessions.some((s) => s.id === sessionId)) {
        return (
          state.workspaces.find((w) => w.id === workspaceId)
            ?.remote_connection_id ?? null
        );
      }
    }
    return null;
  },
});

// Expose store on window in dev builds for debug_eval_js access.
if (import.meta.env.DEV && typeof window !== "undefined") {
  (window as unknown as Record<string, unknown>).__CLAUDETTE_STORE__ =
    useAppStore;
}
