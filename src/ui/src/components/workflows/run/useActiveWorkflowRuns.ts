import { useEffect } from "react";
import { listActiveWorkflowRuns, onWorkflowRunUpdated } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";

let reading = false;
let again = false;

/** Read the list of workflows at work. A change that comes during a read asks
 *  for one more read after it, so the last answer is never older than the last
 *  change. */
export async function loadActiveWorkflowRuns(): Promise<boolean> {
  if (reading) {
    again = true;
    return true;
  }
  reading = true;
  let read = false;
  try {
    do {
      again = false;
      try {
        useAppStore.getState().setActiveWorkflowRuns(await listActiveWorkflowRuns());
        read = true;
      } catch (err) {
        // The list as it was read last stays, until the next change.
        console.warn("Could not read the workflows at work:", err);
      }
    } while (again);
  } finally {
    reading = false;
  }
  return read;
}

/** Waits before reading again when the first read fails. */
export const FIRST_READ_RETRY_MS = [1_000, 3_000, 10_000];

/** Keeps `activeWorkflowRuns` current for as long as the window is open. */
export function useActiveWorkflowRuns(): void {
  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const first = async (attempt: number) => {
      if (await loadActiveWorkflowRuns()) return;
      const wait = FIRST_READ_RETRY_MS[attempt];
      if (wait !== undefined && !cancelled) timer = setTimeout(() => void first(attempt + 1), wait);
    };
    const listening = Promise.resolve()
      .then(() => onWorkflowRunUpdated(() => void loadActiveWorkflowRuns()))
      .catch((err: unknown) => {
        console.warn("Could not listen for workflows:", err);
        return () => {};
      });
    void listening.then(() => {
      if (!cancelled) void first(0);
    });
    return () => {
      cancelled = true;
      clearTimeout(timer);
      void listening.then((stop) => stop());
    };
  }, []);
}
