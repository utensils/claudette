import type { StateCreator } from "zustand";
import { listChildRuns } from "../../services/tauri/childRuns";
import type { ChildRun } from "../../types/childRun";
import { subagentSessionKey } from "../../types/subagent";
import { mergeChildRuns } from "../../utils/childRuns";
import type { AppState } from "../useAppStore";

export interface ChildRunsSlice {
  /** Runs registered by `claudette agent run`, keyed by
   * `subagentSessionKey(connectionId, sessionId)`, oldest first. A cache of
   * the host's `child_runs` table; never persisted on this side. */
  childRuns: Record<string, readonly ChildRun[]>;
  mergeChildRunRows: (connectionId: string | null, runs: readonly ChildRun[]) => void;
  reloadChildRuns: (connectionId: string | null, sessionId: string) => Promise<void>;
}

export const createChildRunsSlice: StateCreator<AppState, [], [], ChildRunsSlice> = (set) => ({
  childRuns: {},
  mergeChildRunRows: (connectionId, runs) => set((state) => {
    let next: Record<string, readonly ChildRun[]> | null = null;
    for (const run of runs) {
      const key = subagentSessionKey(connectionId, run.session_id);
      const rows = (next ?? state.childRuns)[key] ?? [];
      const merged = mergeChildRuns(rows, [run]);
      if (merged === rows) continue;
      next ??= { ...state.childRuns };
      next[key] = merged;
    }
    return next ? { childRuns: next } : state;
  }),
  reloadChildRuns: async (connectionId, sessionId) => {
    try {
      const runs = await listChildRuns(sessionId, connectionId);
      if (Array.isArray(runs)) {
        set((state) => {
          const key = subagentSessionKey(connectionId, sessionId);
          const rows = state.childRuns[key] ?? [];
          const merged = mergeChildRuns(rows, runs.filter((run) => run.session_id === sessionId));
          return merged === rows ? state : { childRuns: { ...state.childRuns, [key]: merged } };
        });
      }
    } catch (err) {
      // Older hosts do not have this command.
      console.debug("Child runs unavailable", err);
    }
  },
});
