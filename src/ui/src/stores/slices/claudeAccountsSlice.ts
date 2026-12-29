import type { StateCreator } from "zustand";
import {
  listClaudeAccounts,
  type ClaudeAccount,
} from "../../services/tauri/claudeAccounts";
import type { AppState } from "../useAppStore";

export interface ClaudeAccountsSlice {
  /** Claudette's extra Claude accounts (the system login is not listed). */
  claudeAccounts: ClaudeAccount[];
  /** Bumped whenever accounts or their repository / workspace assignments
   *  change, so views that read assignments know to refetch. */
  claudeAccountsRevision: number;
  loadClaudeAccounts: () => Promise<ClaudeAccount[]>;
  /** Reload the list and bump the revision after any account change. */
  claudeAccountsChanged: () => Promise<void>;
}

export const createClaudeAccountsSlice: StateCreator<
  AppState,
  [],
  [],
  ClaudeAccountsSlice
> = (set, get) => ({
  claudeAccounts: [],
  claudeAccountsRevision: 0,
  loadClaudeAccounts: async () => {
    try {
      const accounts = await listClaudeAccounts();
      set({ claudeAccounts: accounts });
      return accounts;
    } catch (err) {
      console.error("Failed to load Claude accounts:", err);
      return get().claudeAccounts;
    }
  },
  claudeAccountsChanged: async () => {
    await get().loadClaudeAccounts();
    set((s) => ({ claudeAccountsRevision: s.claudeAccountsRevision + 1 }));
  },
});
