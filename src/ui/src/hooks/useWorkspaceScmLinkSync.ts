import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/useAppStore";
import type { WorkspaceScmLink } from "../types/plugin";

/** Mirrors `LINK_UPDATED_EVENT` in
 *  `src-tauri/src/commands/review_workspace.rs`. */
export const WORKSPACE_SCM_LINK_UPDATED_EVENT = "workspace-scm-link-updated";

/** Keep review links current when the backend writes them: a review workspace
 *  was made (here, from the CLI or on a paired server), or its review
 *  finished. */
export function useWorkspaceScmLinkSync() {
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
