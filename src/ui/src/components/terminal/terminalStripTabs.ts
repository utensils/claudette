import type { TerminalTab } from "../../types";

/**
 * The terminal tabs a workspace's tab strip shows, in their stored order:
 * only tabs that have been opened into the strip (`revealedIds`).
 */
export function stripTerminalTabs(
  tabs: readonly TerminalTab[] | undefined,
  revealedIds: readonly number[] | undefined,
): TerminalTab[] {
  if (!tabs || tabs.length === 0) return [];
  const revealed = new Set(revealedIds ?? []);
  return tabs.filter((tab) => revealed.has(tab.id) && tab.kind !== "agent_task");
}
