import { useAppStore } from "../../../stores/useAppStore";

/** Placeholder until the run page of issue 1558 is merged, which replaces this file. */
export function openWorkflowRun(_runId: string): void {
  useAppStore.getState().openWorkflows();
}
