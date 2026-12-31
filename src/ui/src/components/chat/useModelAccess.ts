import { useEffect } from "react";
import type { ClaudeModelAccess } from "../../services/tauri/claudeAccounts";
import { claudeLoginKey } from "../../stores/slices/claudeAccountsSlice";
import { useAppStore } from "../../stores/useAppStore";
import { useWorkspaceClaudeAccount } from "../auth/claudeAccountChoice";

/**
 * Access badges for the login a workspace's Claude chats run as.
 *
 * Mounting only shows what is stored, so opening the app touches neither the
 * network nor the keychain. Opening the model picker refreshes a result over
 * a day old.
 */
export function useModelAccess(
  workspaceId: string,
  repoId: string | null,
  pickerOpen: boolean,
): ClaudeModelAccess | undefined {
  const account = useWorkspaceClaudeAccount(workspaceId, repoId);
  const ready = account.status === "ready";
  const accountId = account.workspace?.effectiveAccountId ?? null;
  const load = useAppStore((s) => s.loadClaudeModelAccess);
  const access = useAppStore((s) => s.claudeModelAccess[claudeLoginKey(accountId)]);

  useEffect(() => {
    if (ready) void load(accountId, pickerOpen ? "if_stale" : "never");
  }, [ready, accountId, pickerOpen, load]);

  // Until the account is known, another login's badge must not show.
  return ready ? access : undefined;
}
