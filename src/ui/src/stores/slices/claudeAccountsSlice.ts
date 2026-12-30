import type { StateCreator } from "zustand";
import {
  getClaudeModelAccess,
  listClaudeAccounts,
  type ClaudeAccount,
  type ClaudeModelAccess,
  type ClaudeModelAccessRefresh,
} from "../../services/tauri/claudeAccounts";
import type { AppState } from "../useAppStore";

export interface ClaudeAccountsSlice {
  /** Claudette's extra Claude accounts (the system login is not listed). */
  claudeAccounts: ClaudeAccount[];
  /** Bumped whenever accounts or their repository / workspace assignments
   *  change, so views that read assignments know to refetch. */
  claudeAccountsRevision: number;
  /** Access badges per login, keyed by `claudeLoginKey`. */
  claudeModelAccess: Record<string, ClaudeModelAccess>;
  loadClaudeAccounts: () => Promise<ClaudeAccount[]>;
  loadClaudeModelAccess: (
    accountId: string | null,
    refresh: ClaudeModelAccessRefresh,
  ) => Promise<void>;
  /** Reload the list and bump the revision after any account change. */
  claudeAccountsChanged: () => Promise<void>;
}

/** Key of a login in `claudeModelAccess`; `null` is the system login. */
export function claudeLoginKey(accountId: string | null): string {
  return accountId ?? "system";
}

export const createClaudeAccountsSlice: StateCreator<
  AppState,
  [],
  [],
  ClaudeAccountsSlice
> = (set, get) => ({
  claudeAccounts: [],
  claudeAccountsRevision: 0,
  claudeModelAccess: {},
  loadClaudeModelAccess: async (accountId, refresh) => {
    try {
      const access = await getClaudeModelAccess(accountId, refresh);
      set((s) => ({
        claudeModelAccess: { ...s.claudeModelAccess, [claudeLoginKey(accountId)]: access },
      }));
    } catch (err) {
      console.error("Failed to load Claude model access:", err);
    }
  },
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
