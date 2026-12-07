import type { StateCreator } from "zustand";
import { listChatChildProcesses } from "../../services/tauri/childProcesses";
import type { ChildProcessSnapshot } from "../../types/childProcesses";
import { subagentSessionKey } from "../../types/subagent";
import type { AppState } from "../useAppStore";

export interface ChildProcessEntry {
  snapshot: ChildProcessSnapshot;
  /** Local clock when the snapshot arrived; ages tick from here. */
  receivedAt: number;
}

export interface ChildProcessesSlice {
  /** Live (never persisted) process snapshots, keyed by
   * `subagentSessionKey(connectionId, chatSessionId)`. */
  childProcesses: Record<string, ChildProcessEntry>;
  setChildProcessSnapshot: (connectionId: string | null, snapshot: ChildProcessSnapshot) => void;
  reloadChildProcesses: (connectionId: string | null, chatSessionId: string) => Promise<void>;
}

export const createChildProcessesSlice: StateCreator<AppState, [], [], ChildProcessesSlice> = (set, get) => ({
  childProcesses: {},
  setChildProcessSnapshot: (connectionId, snapshot) => set((state) => {
    const key = subagentSessionKey(connectionId, snapshot.chat_session_id);
    const current = state.childProcesses[key];
    // Events and the snapshot request can race; keep the newest sample.
    // Empty snapshots are kept too, so a stale non-empty reply cannot
    // resurrect a cleared list.
    if (current && current.snapshot.sampled_at > snapshot.sampled_at) return state;
    if (!current && snapshot.processes.length === 0) return state;
    return { childProcesses: { ...state.childProcesses, [key]: { snapshot, receivedAt: Date.now() } } };
  }),
  reloadChildProcesses: async (connectionId, chatSessionId) => {
    try {
      const snapshot = await listChatChildProcesses(chatSessionId, connectionId);
      if (snapshot && Array.isArray(snapshot.processes)) get().setChildProcessSnapshot(connectionId, snapshot);
    } catch (err) {
      // Older paired hosts do not have this command.
      console.debug("Child process snapshot unavailable", err);
    }
  },
});
