import { useCallback, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { sleepWorkspace, wakeWorkspace } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { confirmEndsWorkflowRuns } from "../workflows/run/confirmEndsRuns";

/**
 * Sleep / wake handlers for the sidebar's workspace context menu.
 *
 * Sleep is optimistic, like archive: the row flips to sleeping right away
 * (which also makes `TerminalPanel` close the workspace's PTYs) and rolls
 * back if the backend refuses. Sleeping the open workspace deselects it,
 * since opening a workspace is what wakes it.
 */
export function useWorkspaceSleep() {
  const { t } = useTranslation("sidebar");
  const inFlight = useRef(new Set<string>());

  const sleep = useCallback(
    async (wsId: string) => {
      if (inFlight.current.has(wsId)) return;
      const store = useAppStore.getState();
      const snapshot = store.workspaces.find((w) => w.id === wsId);
      if (!snapshot || snapshot.sleeping) return;
      inFlight.current.add(wsId);
      if (!(await confirmEndsWorkflowRuns({ kind: "sleep", workspace_id: wsId }))) {
        inFlight.current.delete(wsId);
        return;
      }
      const wasSelected = store.selectedWorkspaceId === wsId;
      store.updateWorkspace(wsId, { sleeping: true, agent_status: "Idle" });
      if (wasSelected) store.selectWorkspace(null);
      try {
        await sleepWorkspace(wsId);
      } catch (e) {
        console.error("Failed to sleep workspace:", e);
        const after = useAppStore.getState();
        after.updateWorkspace(wsId, {
          sleeping: false,
          agent_status: snapshot.agent_status,
        });
        after.addToast(t("sleep_workspace_failed", { error: String(e) }));
      } finally {
        inFlight.current.delete(wsId);
      }
    },
    [t],
  );

  const wake = useCallback(
    async (wsId: string) => {
      const store = useAppStore.getState();
      store.updateWorkspace(wsId, { sleeping: false });
      try {
        await wakeWorkspace(wsId);
      } catch (e) {
        console.error("Failed to wake workspace:", e);
        const after = useAppStore.getState();
        after.updateWorkspace(wsId, { sleeping: true });
        after.addToast(t("wake_workspace_failed", { error: String(e) }));
      }
    },
    [t],
  );

  return useMemo(() => ({ sleep, wake }), [sleep, wake]);
}
