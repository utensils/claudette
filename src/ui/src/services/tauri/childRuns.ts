import { invoke } from "@tauri-apps/api/core";
import type { ChildRun } from "../../types/childRun";
import { sendRemoteCommand } from "./remote";
import { viaSession } from "./remoteRouting";

// A paired host sends its runs with `command` reduced to the program name
// and without `log_path`: the command line and log stay on the machine that
// ran them.

export function listChildRuns(sessionId: string, connectionId: string | null): Promise<ChildRun[]> {
  if (connectionId) {
    return sendRemoteCommand(connectionId, "list_child_runs", {
      chat_session_id: sessionId,
    }) as Promise<ChildRun[]>;
  }
  return invoke("list_child_runs", { sessionId });
}

/** Sets `stop_requested`; the run's launcher stops its own child. A run in
 * a remote chat is stopped through the paired host that owns the chat. */
export function requestChildRunStop(id: string, sessionId: string): Promise<void> {
  return viaSession(sessionId, "request_child_run_stop", { id }, () =>
    invoke("request_child_run_stop", { id }),
  );
}
