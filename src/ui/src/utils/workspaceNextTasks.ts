import type { ScheduledTask } from "../services/tauri";
import { nextRunAtForWorkspace, type NextRunWorkspace } from "./workspaceNextRun";
import { parseChatTimestamp } from "./parseChatTimestamp";

/** A task that will fire in an existing workspace, with its fire time. */
export interface UpcomingTask {
  task: ScheduledTask;
  atMs: number;
}

/**
 * The upcoming fires aimed at one workspace, soonest first. Same eligibility
 * as `nextRunAtByWorkspace` (enabled, targets an existing workspace, has a
 * pending fire, workspace not archived or remote), so the first entry is the
 * task behind that workspace's Waiting state and "wakes" time. The rest feed
 * "N more tasks here" on the row's hover card.
 *
 * Pure; callers pass `Date`-free inputs and re-derive from the store.
 */
export function upcomingTasksForWorkspace(
  tasks: readonly ScheduledTask[],
  workspace: NextRunWorkspace,
): UpcomingTask[] {
  // Defer the workspace-level rules (archived, remote) to the shared selector.
  if (nextRunAtForWorkspace(tasks, workspace) === null) return [];
  const out: UpcomingTask[] = [];
  for (const task of tasks) {
    if (!task.enabled || task.create_new_workspace) continue;
    if (task.workspace_id !== workspace.id || !task.next_fire_at) continue;
    const atMs = parseChatTimestamp(task.next_fire_at);
    if (Number.isNaN(atMs)) continue;
    out.push({ task, atMs });
  }
  return out.sort((a, b) => a.atMs - b.atMs);
}
