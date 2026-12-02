import { invoke } from "@tauri-apps/api/core";
import type { ChildRun } from "../../types/childRun";

// Child runs are local-only: paired hosts do not expose them yet (the
// command line and log path stay on the machine that ran them), so a remote
// session has none and cannot be asked to stop one.

export function listChildRuns(sessionId: string, connectionId: string | null): Promise<ChildRun[]> {
  if (connectionId) return Promise.resolve([]);
  return invoke("list_child_runs", { sessionId });
}

/** Sets `stop_requested`; the run's launcher stops its own child. */
export function requestChildRunStop(id: string): Promise<void> {
  return invoke("request_child_run_stop", { id });
}
