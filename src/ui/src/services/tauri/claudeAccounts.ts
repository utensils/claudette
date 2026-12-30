import { invoke } from "@tauri-apps/api/core";

/** An extra Claude Code account (the system login is not one). */
export interface ClaudeAccount {
  id: string;
  label: string;
  sort_order: number;
  created_at: string;
}

/** The accounts one repository's workspaces may use. */
export interface RepositoryClaudeAccounts {
  account_ids: string[];
  /** `null` is the system login. */
  default_account_id: string | null;
}

/** A workspace's stored account choice. */
export type WorkspaceClaudeAccountChoice =
  | { kind: "inherit" }
  | { kind: "system_login" }
  | { kind: "account"; account_id: string };

export interface WorkspaceClaudeAccount {
  choice: WorkspaceClaudeAccountChoice;
  /** The account the next turn runs as; `null` is the system login. */
  effectiveAccountId: string | null;
}

export function listClaudeAccounts(): Promise<ClaudeAccount[]> {
  return invoke("list_claude_accounts");
}

export function createClaudeAccount(label: string): Promise<ClaudeAccount> {
  return invoke("create_claude_account", { label });
}

export function renameClaudeAccount(id: string, label: string): Promise<void> {
  return invoke("rename_claude_account", { id, label });
}

export function deleteClaudeAccount(id: string): Promise<void> {
  return invoke("delete_claude_account", { id });
}

export function getRepositoryClaudeAccounts(
  repositoryId: string,
): Promise<RepositoryClaudeAccounts> {
  return invoke("get_repository_claude_accounts", { repositoryId });
}

export function setRepositoryClaudeAccounts(
  repositoryId: string,
  accountIds: string[],
  defaultAccountId: string | null,
): Promise<void> {
  return invoke("set_repository_claude_accounts", {
    repositoryId,
    accountIds,
    defaultAccountId,
  });
}

export function getWorkspaceClaudeAccount(
  workspaceId: string,
): Promise<WorkspaceClaudeAccount> {
  return invoke("get_workspace_claude_account", { workspaceId });
}

export function setWorkspaceClaudeAccount(
  workspaceId: string,
  choice: WorkspaceClaudeAccountChoice,
): Promise<void> {
  return invoke("set_workspace_claude_account", { workspaceId, choice });
}

/** Anthropic's access-program badges for one Claude login. */
export interface ClaudeModelAccess {
  /** Concrete model id to Anthropic's badge text; badged models only. */
  badges: Record<string, string>;
  /** When `badges` was read (Unix ms). `null`: unknown, so an empty `badges`
   *  says nothing about the account. */
  checked_at_ms: number | null;
  /** Why the latest read failed or was skipped. */
  error: string | null;
}

/** `never` only returns what is stored. `if_stale` and `force` may read the
 *  Claude login from the keychain, so use them on a user action only. */
export type ClaudeModelAccessRefresh = "never" | "if_stale" | "force";

/** `accountId: null` is the system login. */
export function getClaudeModelAccess(
  accountId: string | null,
  refresh: ClaudeModelAccessRefresh,
): Promise<ClaudeModelAccess> {
  return invoke("get_claude_model_access", { accountId, refresh });
}
