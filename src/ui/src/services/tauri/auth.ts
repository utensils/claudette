import { invoke } from "@tauri-apps/api/core";

export interface ClaudeAuthStatus {
  state: "signed_in" | "signed_out" | "unknown";
  loggedIn: boolean;
  verified: boolean;
  authMethod: string | null;
  apiProvider: string | null;
  message: string | null;
  email?: string | null;
  orgName?: string | null;
  subscriptionType?: string | null;
}

/** `accountId` checks one of Claudette's extra Claude accounts; omit it for
 *  the system login. */
export function getClaudeAuthStatus(
  validate = false,
  options: { quiet?: boolean; accountId?: string | null } = {},
): Promise<ClaudeAuthStatus> {
  return invoke("get_claude_auth_status", {
    validate,
    quiet: options.quiet ?? false,
    accountId: options.accountId ?? null,
  });
}

/** Sign in the system login, or the extra account `accountId`. */
export function claudeAuthLogin(accountId: string | null = null): Promise<void> {
  return invoke("claude_auth_login", { accountId });
}

export function submitClaudeAuthCode(code: string): Promise<void> {
  return invoke("submit_claude_auth_code", { code });
}

export function cancelClaudeAuthLogin(): Promise<void> {
  return invoke("cancel_claude_auth_login");
}
