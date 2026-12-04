import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { selectActiveSessionId, useAppStore } from "../stores/useAppStore";
import { CHILD_RUN_UPDATED_EVENT, type ChildRun } from "../types/childRun";
import { subagentSessionKey } from "../types/subagent";

/** How often to re-list while a run is open. The host marks a run `lost`
 * only when it is listed (or at startup), so a launcher that was killed
 * without reporting shows up here within this interval. */
export const CHILD_RUN_RECONCILE_MS = 15_000;

/** Keep `childRuns` live for the selected chat: subscribe to
 * `child-run-updated`, then read the chat's runs. */
export function useChildRunSync() {
  const [ready, setReady] = useState(false);
  const sessionId = useAppStore(selectActiveSessionId);
  const connectionId = useAppStore((s) =>
    s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId)?.remote_connection_id,
  );
  const hasRunning = useAppStore((s) =>
    sessionId && connectionId !== undefined
      ? (s.childRuns[subagentSessionKey(connectionId, sessionId)] ?? []).some((run) => run.status === "running")
      : false,
  );
  useEffect(() => {
    let disposed = false;
    const listener = listen<ChildRun & { remote_connection_id?: string }>(
      CHILD_RUN_UPDATED_EVENT,
      ({ payload }) => {
        if (disposed || typeof payload?.id !== "string") return;
        useAppStore.getState().mergeChildRunRows(payload.remote_connection_id ?? null, [payload]);
      },
    ).catch((err: unknown) => {
      // Outside the Tauri webview (tests, browser preview) there is no event bus.
      console.debug("child-run-updated listener unavailable", err);
      return null;
    });
    void listener.then((unlisten) => {
      if (!disposed && unlisten) setReady(true);
    });
    return () => {
      disposed = true;
      void listener.then((unlisten) => unlisten?.());
    };
  }, []);
  useEffect(() => {
    if (!ready || !sessionId || connectionId === undefined) return;
    const reload = () => void useAppStore.getState().reloadChildRuns(connectionId, sessionId);
    reload();
    if (!hasRunning) return;
    const timer = window.setInterval(reload, CHILD_RUN_RECONCILE_MS);
    return () => window.clearInterval(timer);
  }, [ready, sessionId, connectionId, hasRunning]);
}
