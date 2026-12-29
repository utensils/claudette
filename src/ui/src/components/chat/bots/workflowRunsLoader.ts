import { getWorkflowRun, listWorkflowRuns } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";

/** Waits before reading a run again after a failed read. */
export const RUN_READ_RETRY_MS = [1_000, 3_000, 10_000];

// Reads overlap (an update can arrive while a list is being read), so each
// one gets a number when it is asked for, and a run only ever takes the answer
// that was asked for last.
let asked = 0;
const applied = new Map<string, number>();
/** The newest list read that has ended, per workspace. */
const listed = new Map<string, number>();

function apply(workspaceId: string, runs: readonly WorkflowRunDetail[], request: number) {
  const newer = runs.filter((run) => request > (applied.get(run.id) ?? 0));
  if (newer.length === 0) return;
  for (const run of newer) applied.set(run.id, request);
  useAppStore.getState().upsertWorkflowRuns(workspaceId, newer);
}

/** A run as a command returned it just now. */
export function applyWorkflowRun(run: WorkflowRunDetail, request = ++asked): void {
  apply(run.workspace_id, [run], request);
}

/** Read one run again. Only ever reads: a failure is retried, then left for
 *  the run's next update. */
export async function refreshWorkflowRun(runId: string, attempt = 0): Promise<void> {
  const request = ++asked;
  try {
    applyWorkflowRun(await getWorkflowRun(runId), request);
  } catch (err) {
    console.warn("Could not read a bot run:", err);
    const wait = RUN_READ_RETRY_MS[attempt];
    if (wait !== undefined) setTimeout(() => void refreshWorkflowRun(runId, attempt + 1), wait);
  }
}

export async function loadWorkflowRuns(workspaceId: string): Promise<void> {
  const request = ++asked;
  const ended = (failed: boolean) => {
    // A read that was asked for later has already said how it went.
    if (request < (listed.get(workspaceId) ?? 0)) return;
    listed.set(workspaceId, request);
    useAppStore.getState().setWorkflowRunsFailed(workspaceId, failed);
  };
  try {
    apply(workspaceId, await listWorkflowRuns(workspaceId), request);
    ended(false);
  } catch (err) {
    console.warn("Could not read the workspace's bot runs:", err);
    ended(true);
  }
}
