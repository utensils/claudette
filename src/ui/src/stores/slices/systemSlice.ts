import type { StateCreator } from "zustand";
import {
  fileDialogCapability,
  getWorkspaceMetricsBatch,
} from "../../services/tauri";
import type { SlashCommand } from "../../services/tauri";
import type {
  AccountUsageProvider,
  ClaudeCodeUsage,
  UsageSnapshot,
} from "../../types/usage";
import type {
  AnalyticsMetrics,
  DashboardMetrics,
  WorkspaceMetrics,
} from "../../types/metrics";
import type { AppState } from "../useAppStore";

export interface SystemSlice {
  // Claude Code subscription usage (global per-account payload from
  // `get_claude_code_usage`). Read by the Usage panel's Claude card, which
  // needs the raw API shape (plan tier, extra usage).
  claudeCodeUsage: ClaudeCodeUsage | null;
  setClaudeCodeUsage: (usage: ClaudeCodeUsage | null) => void;

  /** Last account-level reading per CLI-backed provider (Codex,
   *  Antigravity), written whenever the Usage panel or the dashboard's
   *  usage card reads one. `null` means the provider had nothing to
   *  report. The sidebar footer meter reads this and never fetches. */
  accountUsage: Partial<Record<AccountUsageProvider, UsageSnapshot | null>>;
  setAccountUsage: (provider: AccountUsageProvider, snapshot: UsageSnapshot | null) => void;

  /** Per-session unified snapshots keyed by `chatSessionId`. Populated by
   *  `useSessionUsagePoller`. Drives the new multi-provider indicator +
   *  popover; one entry per session in flight, evicted by the poller's
   *  cleanup pass. */
  sessionUsage: Record<string, UsageSnapshot>;
  setSessionUsage: (chatSessionId: string, snapshot: UsageSnapshot) => void;
  clearSessionUsage: (chatSessionId: string) => void;

  // Metrics
  dashboardMetrics: DashboardMetrics | null;
  analyticsMetrics: AnalyticsMetrics | null;
  workspaceMetrics: Record<string, WorkspaceMetrics>;
  metricsError: string | null;
  setDashboardMetrics: (metrics: DashboardMetrics | null) => void;
  setAnalyticsMetrics: (metrics: AnalyticsMetrics | null) => void;
  setWorkspaceMetrics: (metrics: Record<string, WorkspaceMetrics>) => void;
  fetchWorkspaceMetricsBatch: (ids: string[]) => Promise<void>;

  // Updater
  updateAvailable: boolean;
  updateVersion: string | null;
  updateDismissed: boolean;
  updateInstallWhenIdle: boolean;
  updateDownloading: boolean;
  updateProgress: number;
  updateChannel: "stable" | "nightly";
  updateError: string | null;
  setUpdateAvailable: (available: boolean, version: string | null) => void;
  setUpdateDismissed: (dismissed: boolean) => void;
  setUpdateInstallWhenIdle: (enabled: boolean) => void;
  setUpdateDownloading: (downloading: boolean) => void;
  setUpdateProgress: (progress: number) => void;
  setUpdateChannel: (channel: "stable" | "nightly") => void;
  setUpdateError: (error: string | null) => void;

  // App info
  appVersion: string | null;
  setAppVersion: (version: string | null) => void;

  // Slash commands (shared so native dispatch can honor file-based shadows)
  slashCommandsByWorkspace: Record<string, SlashCommand[]>;
  setSlashCommands: (wsId: string, cmds: SlashCommand[]) => void;

  // Native file-picker availability. `null` until the boot-time probe
  // completes; afterwards either true (Tauri's dialog plugin will
  // work) or false (Linux without xdg-desktop-portal — Browse
  // buttons should hide rather than crash the app). Components
  // should treat `null` like "available" so the UI isn't briefly
  // missing controls during the ~200 ms boot probe.
  fileDialogAvailable: boolean | null;
  fetchFileDialogCapability: () => Promise<void>;
}

export const createSystemSlice: StateCreator<
  AppState,
  [],
  [],
  SystemSlice
> = (set) => ({
  claudeCodeUsage: null,
  setClaudeCodeUsage: (usage) => set({ claudeCodeUsage: usage }),

  accountUsage: {},
  setAccountUsage: (provider, snapshot) =>
    set((state) => ({ accountUsage: { ...state.accountUsage, [provider]: snapshot } })),

  sessionUsage: {},
  setSessionUsage: (chatSessionId, snapshot) =>
    set((state) => ({
      sessionUsage: { ...state.sessionUsage, [chatSessionId]: snapshot },
    })),
  clearSessionUsage: (chatSessionId) =>
    set((state) => {
      if (!(chatSessionId in state.sessionUsage)) return state;
      const next = { ...state.sessionUsage };
      delete next[chatSessionId];
      return { sessionUsage: next };
    }),

  dashboardMetrics: null,
  analyticsMetrics: null,
  workspaceMetrics: {},
  metricsError: null,
  setDashboardMetrics: (metrics) =>
    set({ dashboardMetrics: metrics, metricsError: null }),
  setAnalyticsMetrics: (metrics) =>
    set({ analyticsMetrics: metrics, metricsError: null }),
  setWorkspaceMetrics: (metrics) => set({ workspaceMetrics: metrics }),
  fetchWorkspaceMetricsBatch: async (ids) => {
    if (ids.length === 0) {
      set({ workspaceMetrics: {}, metricsError: null });
      return;
    }
    try {
      const metrics = await getWorkspaceMetricsBatch(ids);
      set({ workspaceMetrics: metrics, metricsError: null });
    } catch (e) {
      set({ metricsError: String(e) });
    }
  },

  updateAvailable: false,
  updateVersion: null,
  updateDismissed: false,
  updateInstallWhenIdle: false,
  updateDownloading: false,
  updateProgress: 0,
  updateChannel: "stable",
  updateError: null,
  setUpdateAvailable: (available, version) =>
    set((state) => ({
      updateAvailable: available,
      updateVersion: version,
      updateDismissed:
        version === state.updateVersion ? state.updateDismissed : false,
      updateError: null,
    })),
  setUpdateDismissed: (dismissed) => set({ updateDismissed: dismissed }),
  setUpdateInstallWhenIdle: (enabled) =>
    set({ updateInstallWhenIdle: enabled }),
  setUpdateDownloading: (downloading) =>
    set((state) => ({
      updateDownloading: downloading,
      updateError: downloading ? null : state.updateError,
    })),
  setUpdateProgress: (progress) => set({ updateProgress: progress }),
  setUpdateChannel: (channel) =>
    set({
      updateChannel: channel,
      updateAvailable: false,
      updateVersion: null,
      updateDismissed: false,
      updateInstallWhenIdle: false,
      updateError: null,
    }),
  setUpdateError: (error) => set({ updateError: error }),

  appVersion: null,
  setAppVersion: (version) => set({ appVersion: version }),

  slashCommandsByWorkspace: {},
  setSlashCommands: (wsId, cmds) =>
    set((s) => ({
      slashCommandsByWorkspace: { ...s.slashCommandsByWorkspace, [wsId]: cmds },
    })),

  fileDialogAvailable: null,
  fetchFileDialogCapability: async () => {
    try {
      const available = await fileDialogCapability();
      set({ fileDialogAvailable: available });
    } catch {
      // If the command itself fails, default to "available" rather
      // than "missing" — the alternative is hiding Browse buttons
      // on a working system because of a transient IPC hiccup.
      set({ fileDialogAvailable: true });
    }
  },
});
