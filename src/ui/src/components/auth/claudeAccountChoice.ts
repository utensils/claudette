import { useEffect, useState } from "react";
import {
  getRepositoryClaudeAccounts,
  getWorkspaceClaudeAccount,
  type ClaudeAccount,
  type RepositoryClaudeAccounts,
  type WorkspaceClaudeAccount,
  type WorkspaceClaudeAccountChoice,
} from "../../services/tauri/claudeAccounts";
import { useAppStore } from "../../stores/useAppStore";

/** One row of the workspace account menu. */
export interface ClaudeAccountMenuOption {
  key: string;
  choice: WorkspaceClaudeAccountChoice;
  /** Account id the row stands for; `null` is the system login. For the
   *  inherit row, the repository default it resolves to. */
  accountId: string | null;
  selected: boolean;
}

function sameChoice(
  a: WorkspaceClaudeAccountChoice,
  b: WorkspaceClaudeAccountChoice,
): boolean {
  if (a.kind !== b.kind) return false;
  return a.kind !== "account" || a.account_id === (b as typeof a).account_id;
}

/** The label for an account id, `systemLogin` for `null`, and the raw id for
 *  an account that is no longer listed. */
export function claudeAccountLabel(
  accounts: ClaudeAccount[],
  accountId: string | null,
  systemLogin: string,
): string {
  if (accountId === null) return systemLogin;
  return accounts.find((a) => a.id === accountId)?.label ?? accountId;
}

/**
 * Rows for the workspace account menu: follow the repository default, the
 * system login, then every account enabled for the repository, in the
 * user's account order. A stored choice that is no longer enabled selects
 * the inherit row, matching what the backend resolves.
 */
export function buildClaudeAccountMenuOptions(
  accounts: ClaudeAccount[],
  repo: RepositoryClaudeAccounts,
  choice: WorkspaceClaudeAccountChoice,
): ClaudeAccountMenuOption[] {
  const enabled = accounts.filter((a) => repo.account_ids.includes(a.id));
  const effectiveChoice: WorkspaceClaudeAccountChoice =
    choice.kind === "account" && !repo.account_ids.includes(choice.account_id)
      ? { kind: "inherit" }
      : choice;
  const rows: ClaudeAccountMenuOption[] = [
    {
      key: "inherit",
      choice: { kind: "inherit" },
      accountId: repo.default_account_id,
      selected: false,
    },
    {
      key: "system_login",
      choice: { kind: "system_login" },
      accountId: null,
      selected: false,
    },
    ...enabled.map((a) => ({
      key: `account:${a.id}`,
      choice: { kind: "account", account_id: a.id } as WorkspaceClaudeAccountChoice,
      accountId: a.id,
      selected: false,
    })),
  ];
  return rows.map((row) => ({
    ...row,
    selected: sameChoice(row.choice, effectiveChoice),
  }));
}

export type WorkspaceClaudeAccountState =
  | { status: "loading"; repo: null; workspace: null }
  | { status: "error"; repo: null; workspace: null; error: string }
  | {
      status: "ready";
      repo: RepositoryClaudeAccounts | null;
      workspace: WorkspaceClaudeAccount | null;
    };

/** Who a Claude sign-in started from a workspace must target. */
export type ClaudeSignInTarget =
  | { kind: "wait" }
  | { kind: "error"; error: string }
  | { kind: "ready"; accountId: string | null };

/**
 * Never guess: until the workspace's account is known, a sign-in must wait,
 * and if it can't be known it must fail. Falling back to the system login
 * would let the user complete a browser flow as one account and overwrite
 * another's login.
 */
export function claudeSignInTarget(state: WorkspaceClaudeAccountState): ClaudeSignInTarget {
  if (state.status === "loading") return { kind: "wait" };
  if (state.status === "error") return { kind: "error", error: state.error };
  return { kind: "ready", accountId: state.workspace?.effectiveAccountId ?? null };
}

const LOADING: WorkspaceClaudeAccountState = { status: "loading", repo: null, workspace: null };

/** A workspace's account assignment, refetched whenever accounts change.
 *  Goes back to `loading` when the workspace changes, so a previous
 *  workspace's account is never reported for the new one. */
export function useWorkspaceClaudeAccount(
  workspaceId: string | null,
  repoId: string | null,
): WorkspaceClaudeAccountState {
  const revision = useAppStore((s) => s.claudeAccountsRevision);
  const key = `${workspaceId ?? ""}|${repoId ?? ""}`;
  const [loaded, setLoaded] = useState<{ key: string; state: WorkspaceClaudeAccountState }>({
    key: "",
    state: LOADING,
  });

  useEffect(() => {
    let cancelled = false;
    if (!workspaceId || !repoId) {
      setLoaded({ key, state: { status: "ready", repo: null, workspace: null } });
      return;
    }
    Promise.all([getRepositoryClaudeAccounts(repoId), getWorkspaceClaudeAccount(workspaceId)])
      .then(([repo, workspace]) => {
        if (!cancelled) setLoaded({ key, state: { status: "ready", repo, workspace } });
      })
      .catch((err) => {
        console.error("Failed to load the workspace's Claude account:", err);
        if (!cancelled) {
          setLoaded({
            key,
            state: { status: "error", repo: null, workspace: null, error: String(err) },
          });
        }
      });
    return () => {
      cancelled = true;
    };
  }, [key, workspaceId, repoId, revision]);

  return loaded.key === key ? loaded.state : LOADING;
}
