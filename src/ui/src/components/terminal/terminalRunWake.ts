import type { Workspace } from "../../types/workspace";

/**
 * A scheduled run can wake a sleeping workspace without the user opening it
 * (`woken_for_run_at` set, `sleeping` cleared). Its terminals must stay
 * closed exactly as while asleep, or the wake would start shells (and a
 * possibly slow env resolve) in a workspace nobody is looking at.
 *
 * True when `ws` is awake only for a run and is not the selected workspace.
 * `hasLiveTerminals` keeps terminals the user already opened: once opened,
 * the marker stays until the run ends, and switching away must not close
 * those shells (a close would delete their tabs).
 *
 * Remote rows never apply: a paired server decides its own sleep.
 */
export function holdsTerminalsClosedForRunWake(
  ws: Pick<Workspace, "id" | "woken_for_run_at" | "remote_connection_id"> | undefined,
  selectedWorkspaceId: string | null,
  hasLiveTerminals: boolean,
): boolean {
  if (!ws || ws.remote_connection_id) return false;
  if (!ws.woken_for_run_at) return false;
  if (ws.id === selectedWorkspaceId) return false;
  return !hasLiveTerminals;
}
