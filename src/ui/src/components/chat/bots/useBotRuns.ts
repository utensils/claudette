import { useEffect, useMemo } from "react";
import { onWorkflowRunUpdated } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";
import { loadWorkflowRuns, refreshWorkflowRun } from "./workflowRunsLoader";

const NONE: WorkflowRunDetail[] = [];

/** The bot runs called from a chat, kept current while the chat is shown. */
export function useBotRuns(
  workspaceId: string | null,
  sessionId: string | null,
  isRemote: boolean,
): WorkflowRunDetail[] {
  useEffect(() => {
    if (!workspaceId || isRemote) return;
    let cancelled = false;
    // Listen before reading, so no change falls between the two.
    const listening = Promise.resolve()
      .then(() =>
        onWorkflowRunUpdated((update) => {
          if (update.workspace_id === null || update.workspace_id === workspaceId) {
            void refreshWorkflowRun(update.run_id);
          }
        }),
      )
      .catch((err: unknown) => {
        console.warn("Could not listen for bot runs:", err);
        return () => {};
      });
    void listening.then((stop) => {
      if (cancelled) stop();
      else void loadWorkflowRuns(workspaceId);
    });
    return () => {
      cancelled = true;
      void listening.then((stop) => stop());
    };
  }, [workspaceId, isRemote]);

  const runs = useAppStore((s) => (workspaceId ? s.workflowRuns[workspaceId] : undefined));
  return useMemo(() => {
    const own = (runs ?? []).filter((r) => sessionId !== null && r.origin_session_id === sessionId);
    return own.length === 0 ? NONE : own;
  }, [runs, sessionId]);
}
