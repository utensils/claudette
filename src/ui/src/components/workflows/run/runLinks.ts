import { loadDiffFiles } from "../../../services/tauri/diff";
import { useAppStore } from "../../../stores/useAppStore";

/** Show a chat of a workspace. */
export function openRunChat(workspaceId: string, sessionId: string): void {
  const store = useAppStore.getState();
  store.selectWorkspace(workspaceId);
  store.selectSession(workspaceId, sessionId);
}

const whereTheOwnerIs = () => {
  const s = useAppStore.getState();
  return JSON.stringify([s.workflowsOpen, s.workflowsRunId, s.selectedWorkspaceId, s.settingsOpen]);
};

/** Show what one commit changed: its first file, with the others listed beside
 *  it. "gone" when the commit is no longer among the branch's, and "left" when
 *  the owner went elsewhere while it was read. */
export async function openCommit(workspaceId: string, hash: string): Promise<"opened" | "gone" | "left"> {
  const before = whereTheOwnerIs();
  const { commits } = await loadDiffFiles(workspaceId);
  const commit = commits?.find((c) => c.hash === hash);
  const file = commit?.files[0];
  if (whereTheOwnerIs() !== before) return "left";
  if (!file) return "gone";
  const store = useAppStore.getState();
  store.selectWorkspace(workspaceId);
  store.openDiffTab(workspaceId, file.path, "committed");
  store.setDiffSelectedCommitHash(hash);
  store.setRightSidebarTabForWorkspace(workspaceId, "changes");
  if (!useAppStore.getState().rightSidebarVisible) store.toggleRightSidebar();
  return "opened";
}
