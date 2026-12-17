import type { Workspace } from "../../types/workspace";

type RunWakeWorkspace = Pick<Workspace, "id" | "woken_for_run_at" | "remote_connection_id">;

/**
 * A scheduled run can wake a sleeping workspace without the user opening it
 * (`woken_for_run_at` set, `sleeping` cleared). Its terminals must stay
 * closed exactly as while asleep, or the wake would start shells (and a
 * possibly slow env resolve) in a workspace nobody is looking at.
 *
 * "Opened" is tracked per workspace and marker (workspace id -> the
 * `woken_for_run_at` value), mirroring the backend's `RunWakeOpens`: the
 * marker stays set after the user opens the workspace, so a later switch
 * away must not close their shells (that would delete the tabs), and a new
 * run wake (a new marker) starts unopened again.
 */
export function noteRunWakeOpen(
  opens: Map<string, string>,
  ws: RunWakeWorkspace | undefined,
  selectedWorkspaceId: string | null,
  hasQueuedTerminalCommand: boolean,
): void {
  if (!ws || ws.remote_connection_id || !ws.woken_for_run_at) return;
  if (ws.id === selectedWorkspaceId || hasQueuedTerminalCommand) {
    opens.set(ws.id, ws.woken_for_run_at);
  }
}

/**
 * True when `ws` is awake only for a run and the user has not opened it for
 * this run. Remote rows never apply: a paired server decides its own sleep.
 */
export function holdsTerminalsClosedForRunWake(
  ws: RunWakeWorkspace | undefined,
  selectedWorkspaceId: string | null,
  opens: ReadonlyMap<string, string>,
): boolean {
  if (!ws || ws.remote_connection_id) return false;
  if (!ws.woken_for_run_at) return false;
  if (ws.id === selectedWorkspaceId) return false;
  return opens.get(ws.id) !== ws.woken_for_run_at;
}
