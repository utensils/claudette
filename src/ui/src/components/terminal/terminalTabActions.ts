import { ask } from "@tauri-apps/plugin-dialog";
import i18n from "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import {
  createTerminalTab,
  deleteTerminalTab,
  ensureClaudetteTerminalTab,
  listTerminalTabs,
  stopAgentBackgroundTask,
} from "../../services/tauri";
import { isWorkspaceEnvironmentPreparing } from "../../utils/workspaceEnvironment";
import type { TerminalTab } from "../../types/terminal";
import { stripTerminalTabs } from "./terminalStripTabs";

// Terminal tabs live in the workspace tab strip beside chats. These are the
// strip's terminal actions, shared by the strip, the "+" menu, the panel
// toggle and the hotkeys so every path opens, shows and closes terminals the
// same way. `TerminalPanel` owns the xterm and PTY instances; it reacts to
// the store changes made here.

/**
 * How long a terminal spawn waits for the workspace environment (nix,
 * direnv, mise and so on) to finish resolving, so a shell never inherits a
 * stale or partial env.
 */
const TERMINAL_ENV_WAIT_MS = 5 * 60 * 1000;

export async function waitForWorkspaceEnvironment(workspaceId: string): Promise<void> {
  const deadline = Date.now() + TERMINAL_ENV_WAIT_MS;
  while (Date.now() < deadline) {
    if (!isWorkspaceEnvironmentPreparing(useAppStore.getState(), workspaceId)) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

/**
 * Selecting a terminal tab normally moves keyboard focus into its shell.
 * Arrowing along the tab strip must not: focus has to stay on the strip so
 * the next arrow key moves to the next tab. The strip sets this before such
 * a selection; `TerminalPanel` consumes it instead of focusing the shell.
 */
export const terminalFocusGuard = { skipNextFocus: false };

/** The terminal tabs the workspace's strip shows right now. */
export function currentStripTerminalTabs(workspaceId: string): TerminalTab[] {
  const s = useAppStore.getState();
  return stripTerminalTabs(
    s.terminalTabs[workspaceId],
    s.revealedTerminalTabIds[workspaceId],
    s.claudetteTerminalEnabled,
  );
}

const creatingFor = new Set<string>();

/**
 * Open a new shell tab in the workspace and make it the main pane. Waits for
 * the workspace environment first rather than refusing while it prepares.
 * A second call while one is in flight for the same workspace is dropped,
 * so a double click opens one tab.
 */
export async function openNewTerminalTab(workspaceId: string): Promise<TerminalTab | null> {
  if (creatingFor.has(workspaceId)) return null;
  creatingFor.add(workspaceId);
  try {
    await waitForWorkspaceEnvironment(workspaceId);
    const tab = await createTerminalTab(workspaceId);
    useAppStore.getState().addTerminalTab(workspaceId, tab);
    return tab;
  } catch (err) {
    console.error("Failed to create terminal tab:", err);
    useAppStore.getState().addToast(i18n.t("terminal_open_failed", { error: String(err) }));
    return null;
  } finally {
    creatingFor.delete(workspaceId);
  }
}

/**
 * Show the workspace's terminal view: its active strip terminal tab, else
 * the first one, else a new shell.
 */
export async function showTerminalView(workspaceId: string): Promise<void> {
  const store = useAppStore.getState();
  const strip = currentStripTerminalTabs(workspaceId);
  if (strip.length === 0) {
    await openNewTerminalTab(workspaceId);
    return;
  }
  const active = store.activeTerminalTabId[workspaceId] ?? null;
  const target = strip.find((t) => t.id === active) ?? strip[0];
  store.selectTerminalTab(workspaceId, target.id);
}

/** The terminal toggle (button, hotkey, palette): leave the terminal view
 *  for the chat, or show it. */
export async function toggleTerminalView(): Promise<void> {
  const store = useAppStore.getState();
  const wsId = store.selectedWorkspaceId;
  if (!wsId) return;
  if (store.terminalViewByWorkspace[wsId]) {
    store.setTerminalViewActive(wsId, false);
    return;
  }
  await showTerminalView(wsId);
}

/**
 * Close a terminal tab from the strip. A shell tab is deleted (its PTY
 * closes with it); the read-only Claudette terminal is only hidden again,
 * since its row and transcript are workspace-wide and the backend writes to
 * it whether or not it shows.
 */
export async function closeStripTerminalTab(workspaceId: string, tabId: number): Promise<void> {
  const store = useAppStore.getState();
  const tab = (store.terminalTabs[workspaceId] ?? []).find((t) => t.id === tabId);
  if (!tab) return;
  if (tab.kind === "agent_task") {
    store.concealTerminalTab(workspaceId, tabId);
    return;
  }
  try {
    await deleteTerminalTab(tabId);
    useAppStore.getState().removeTerminalTab(workspaceId, tabId);
  } catch (err) {
    console.error("Failed to close terminal tab:", err);
  }
}

/**
 * A setup script is starting: put the workspace's Claudette terminal (which
 * the backend streams setup output into) in the strip, without selecting
 * it, so the chat keeps focus. Skipped while Settings > General > Claudette
 * terminal is off, which opts out of that read-only tab.
 */
export async function revealSetupTerminal(
  workspaceId: string,
  sessionId: string,
): Promise<void> {
  if (!useAppStore.getState().claudetteTerminalEnabled) return;
  try {
    const tab = await ensureClaudetteTerminalTab(workspaceId, sessionId);
    const tabs = await listTerminalTabs(workspaceId);
    const store = useAppStore.getState();
    store.setTerminalTabs(workspaceId, tabs);
    store.revealTerminalTab(workspaceId, tab.id);
  } catch (err) {
    console.error("Failed to show the setup terminal:", err);
  }
}

/**
 * Show the workspace's read-only Claudette terminal (setup, environment and
 * agent shell transcript) as a tab and select it. It stays out of the strip
 * by default, so this is how to reach it without a setup run or a
 * background task.
 */
export async function openClaudetteTerminal(workspaceId: string): Promise<void> {
  const store = useAppStore.getState();
  const sessionId = store.selectedSessionIdByWorkspaceId[workspaceId];
  if (!sessionId) return;
  try {
    const tab = await ensureClaudetteTerminalTab(workspaceId, sessionId);
    const tabs = await listTerminalTabs(workspaceId);
    const next = useAppStore.getState();
    next.setTerminalTabs(workspaceId, tabs);
    next.selectTerminalTab(workspaceId, tab.id);
  } catch (err) {
    console.error("Failed to open the Claudette terminal:", err);
  }
}

/** Ask, then stop an agent's background task shown in a Claudette terminal
 *  tab. */
export async function stopAgentTaskWithConfirm(tab: TerminalTab): Promise<void> {
  if (!tab.agent_chat_session_id || !tab.agent_task_id) return;
  const label = tab.task_summary?.trim() || tab.title || tab.agent_task_id;
  // Tauri 2 webviews silently no-op `window.confirm()`; the plugin-dialog's
  // `ask()` shows a real prompt.
  const ok = await ask(i18n.t("terminal_stop_task_confirm", { label }), {
    title: i18n.t("terminal_stop_task_title"),
    kind: "warning",
    okLabel: i18n.t("terminal_stop"),
    cancelLabel: i18n.t("cancel"),
  });
  if (!ok) return;
  try {
    await stopAgentBackgroundTask(tab.agent_chat_session_id, tab.agent_task_id);
  } catch (err) {
    console.error("Failed to stop agent background task:", err);
  }
}

/** Whether a Claudette terminal tab's background task can still be
 *  stopped. */
export function agentTaskStoppable(tab: TerminalTab): boolean {
  return (
    tab.kind === "agent_task" &&
    !!tab.agent_task_id &&
    ["starting", "running"].includes((tab.task_status ?? "").toLowerCase())
  );
}
