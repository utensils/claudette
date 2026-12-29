import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryStatusSnapshot, NeedItem } from "../../../types/factory";
import { restoreSessionIfArchived } from "../restoreSessionIfArchived";

/**
 * Opens a worker or lead session in the main view. The workspace comes from
 * the caller or, failing that, from whichever workspace holds the session.
 * Restores the session if it was archived (e.g. a resolved review tab).
 * Returns false when neither is known.
 */
export function openSession(workspaceId: string | null | undefined, sessionId: string | null | undefined): boolean {
  const s = useAppStore.getState();
  let workspace = workspaceId ?? null;
  if (!workspace && sessionId) {
    for (const [id, sessions] of Object.entries(s.sessionsByWorkspace)) {
      if (sessions.some((x) => x.id === sessionId)) {
        workspace = id;
        break;
      }
    }
  }
  if (!workspace) return false;
  s.selectWorkspace(workspace);
  if (sessionId) {
    s.selectSession(workspace, sessionId);
    void restoreSessionIfArchived(workspace, sessionId);
  }
  return true;
}

/** The workspace of the run a need is about; `NeedItem` carries none of its own. */
export function workspaceForNeed(
  item: Pick<NeedItem, "run_id" | "task_id">,
  snapshot: FactoryStatusSnapshot | undefined,
  tasks: readonly { id: string; workspace_id: string | null }[],
): string | null {
  const run = item.run_id ? snapshot?.active_runs.find((r) => r.id === item.run_id) : undefined;
  if (run?.workspace_id) return run.workspace_id;
  return tasks.find((t) => t.id === item.task_id)?.workspace_id ?? null;
}
