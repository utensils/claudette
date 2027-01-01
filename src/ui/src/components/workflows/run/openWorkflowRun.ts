import { useAppStore } from "../../../stores/useAppStore";

/** Show the page of one run, from wherever the owner is. Its back link returns
 *  there. */
export function openWorkflowRun(runId: string): void {
  useAppStore.getState().showWorkflowRun(runId);
}
