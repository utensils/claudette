import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { listChatSessions } from "../services/tauri/chatSessions";
import { useAppStore } from "../stores/useAppStore";
import type { WorkspaceScmLink } from "../types/plugin";

/** Mirrors `LINK_UPDATED_EVENT` in
 *  `src-tauri/src/commands/review_workspace.rs`. */
export const WORKSPACE_SCM_LINK_UPDATED_EVENT = "workspace-scm-link-updated";

const loading = new Set<string>();

/** Load the chat sessions of a review nobody has opened. The store drops
 *  "needs you" updates for a session it doesn't have, so the review would
 *  wait for an answer unseen. */
function loadReviewSessions(links: Record<string, WorkspaceScmLink>) {
  const loaded = useAppStore.getState().sessionsLoadedByWorkspace;
  for (const { workspace_id: wsId, review_run: run, remote_connection_id: remote } of
    Object.values(links)) {
    if (run?.state !== "running" && run?.state !== "waiting") continue;
    if (remote || loaded[wsId] || loading.has(wsId)) continue;
    loading.add(wsId);
    listChatSessions(wsId)
      .then((sessions) => {
        const store = useAppStore.getState();
        if (!store.sessionsLoadedByWorkspace[wsId]) {
          store.setSessionsForWorkspace(wsId, sessions);
        }
      })
      .catch((e: unknown) => {
        console.warn("[review] could not load the review's sessions:", e);
      })
      .finally(() => loading.delete(wsId));
  }
}

/** Keep review links current when the backend writes them: a review started
 *  (here, from the CLI or on a paired server) or ended, however it ended. */
export function useWorkspaceScmLinkSync() {
  // Subscribed by hand: the hook runs in `App`, which must not re-render on
  // every link change.
  useEffect(() => {
    loadReviewSessions(useAppStore.getState().workspaceScmLinks);
    return useAppStore.subscribe((state, prev) => {
      if (state.workspaceScmLinks !== prev.workspaceScmLinks) {
        loadReviewSessions(state.workspaceScmLinks);
      }
    });
  }, []);

  useEffect(() => {
    const unlisten = listen<WorkspaceScmLink>(
      WORKSPACE_SCM_LINK_UPDATED_EVENT,
      (event) => {
        useAppStore.getState().setWorkspaceScmLink(event.payload);
      },
    );
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);
}
