import type { TerminalTab } from "../../types";

/**
 * The terminal tabs a workspace's tab strip shows, in their stored order:
 * only tabs that have been opened into the strip (`revealedIds`).
 *
 * The terminal tab table holds rows nobody chose to open: the read-only
 * Claudette terminal the backend creates for every workspace, and the
 * "Terminal 1" the old bottom panel created in every workspace it was ever
 * shown in. Listing every row would put a terminal beside every chat, so a
 * row shows only once something opened it: the user (the "+" menu, the
 * terminal toggle, a "run in terminal" command, the Agents panel) or a
 * setup script starting. A Claudette terminal also hides while Settings >
 * General > Claudette terminal is off.
 */
export function stripTerminalTabs(
  tabs: readonly TerminalTab[] | undefined,
  revealedIds: readonly number[] | undefined,
  claudetteTerminalEnabled: boolean,
): TerminalTab[] {
  if (!tabs || tabs.length === 0) return [];
  const revealed = new Set(revealedIds ?? []);
  return tabs.filter(
    (tab) =>
      revealed.has(tab.id) && (tab.kind !== "agent_task" || claudetteTerminalEnabled),
  );
}
