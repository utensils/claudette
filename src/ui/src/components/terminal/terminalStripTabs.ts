import type { TerminalTab } from "../../types";

/**
 * The terminal tabs a workspace's tab strip shows, in their stored order.
 *
 * - A PTY tab (one the user opened) always shows.
 * - A read-only Claudette terminal (`agent_task`) tab shows only once it has
 *   been revealed (a setup script started, or the user opened it from the
 *   Agents panel), and never while Settings > General > Claudette terminal is
 *   off. The backend creates that tab for every workspace, so showing it
 *   unconditionally would put a terminal beside every chat.
 */
export function stripTerminalTabs(
  tabs: readonly TerminalTab[] | undefined,
  revealedIds: readonly number[] | undefined,
  claudetteTerminalEnabled: boolean,
): TerminalTab[] {
  if (!tabs || tabs.length === 0) return [];
  const revealed = new Set(revealedIds ?? []);
  return tabs.filter((tab) =>
    tab.kind === "agent_task"
      ? claudetteTerminalEnabled && revealed.has(tab.id)
      : true,
  );
}
