import type { Factory, FactoryTask } from "../types/factory";

/**
 * Returns true when `wsId` is a worker workspace belonging to an active or
 * paused factory and the user has not opted into per-subagent notifications.
 *
 * Lead workspaces, standalone workspaces, and workspaces of completed or
 * archived factories are never suppressed here.
 */
export function shouldSuppressFactoryUnread(
  wsId: string,
  factories: Factory[],
  tasksByFactory: Record<string, FactoryTask[]>,
  factorySubagentNotifications: boolean,
): boolean {
  if (factorySubagentNotifications) return false;
  for (const factory of factories) {
    if (factory.status !== "active" && factory.status !== "paused") continue;
    if (factory.lead_workspace_id === wsId) continue;
    const tasks = tasksByFactory[factory.id];
    if (tasks?.some((t) => t.workspace_id === wsId)) {
      return true;
    }
  }
  return false;
}
