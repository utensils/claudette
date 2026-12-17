import type { ScheduledTask } from "../services/tauri";
import type { Workspace } from "../types/workspace";
import { parseChatTimestamp } from "./parseChatTimestamp";

/** The workspace fields the Waiting derivation reads. */
export type NextRunWorkspace = Pick<Workspace, "id" | "status" | "remote_connection_id">;

/**
 * The soonest upcoming scheduled fire (`next_fire_at`, as the backend wrote
 * it) for each workspace that has one, keyed by workspace id. This is the
 * single source for the derived Waiting state: `agentStatusState({ nextRunAt })`
 * turns an otherwise idle workspace into "waiting" when this has an entry.
 *
 * Counts only enabled tasks that target an existing workspace. Tasks that
 * create a new workspace per run (`create_new_workspace`) don't belong to
 * any existing workspace; paused tasks (`enabled: false`) and tasks with no
 * pending fire don't count. Archived and remote workspaces are left out
 * (remote workspaces have no schedule data and stay Idle).
 *
 * Pure: reads only its arguments, so callers re-derive it from the store's
 * `scheduledTasks` (kept fresh by `scheduled-tasks-changed`) with no timers.
 */
export function nextRunAtByWorkspace(
  tasks: readonly ScheduledTask[],
  workspaces: readonly NextRunWorkspace[],
): ReadonlyMap<string, string> {
  const eligible = new Set<string>();
  for (const ws of workspaces) {
    if (ws.status === "Archived" || ws.remote_connection_id) continue;
    eligible.add(ws.id);
  }
  const next = new Map<string, { at: string; ms: number }>();
  for (const task of tasks) {
    if (!task.enabled || task.create_new_workspace) continue;
    if (!task.workspace_id || !task.next_fire_at) continue;
    if (!eligible.has(task.workspace_id)) continue;
    const ms = parseChatTimestamp(task.next_fire_at);
    if (Number.isNaN(ms)) continue;
    const cur = next.get(task.workspace_id);
    if (!cur || ms < cur.ms) next.set(task.workspace_id, { at: task.next_fire_at, ms });
  }
  return new Map([...next].map(([id, v]) => [id, v.at]));
}

/** `nextRunAtByWorkspace` for a single workspace, as a primitive that is
 *  safe to return from a Zustand selector. */
export function nextRunAtForWorkspace(
  tasks: readonly ScheduledTask[],
  workspace: NextRunWorkspace,
): string | null {
  return nextRunAtByWorkspace(tasks, [workspace]).get(workspace.id) ?? null;
}
