import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { selectActiveSessionId, useAppStore } from "../stores/useAppStore";
import type { ChildProcessSnapshot } from "../types/childProcesses";

/** Keep `childProcesses` live for the selected chat: subscribe to
 * `chat-child-processes`, then read the current snapshot. */
export function useChildProcessSync() {
  const [ready, setReady] = useState(false);
  const sessionId = useAppStore(selectActiveSessionId);
  const connectionId = useAppStore((s) =>
    s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId)?.remote_connection_id,
  );
  useEffect(() => {
    let disposed = false;
    const listener = listen<ChildProcessSnapshot & { remote_connection_id?: string }>(
      "chat-child-processes",
      ({ payload }) => {
        if (disposed || !Array.isArray(payload.processes)) return;
        useAppStore.getState().setChildProcessSnapshot(payload.remote_connection_id ?? null, payload);
      },
    ).catch((err: unknown) => {
      // Outside the Tauri webview (tests, browser preview) there is no event bus.
      console.debug("chat-child-processes listener unavailable", err);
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
    if (ready && sessionId && connectionId !== undefined) {
      void useAppStore.getState().reloadChildProcesses(connectionId, sessionId);
    }
  }, [ready, sessionId, connectionId]);
}
