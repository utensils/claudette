import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  getRepositoryClaudeAccounts,
  setRepositoryClaudeAccounts,
  type RepositoryClaudeAccounts,
} from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import styles from "../Settings.module.css";

/** Toggle `accountId` in a repository's assignment. Disabling the default
 *  account resets the default to the system login, so the stored default is
 *  always one of the enabled accounts. */
export function toggleRepositoryAccount(
  current: RepositoryClaudeAccounts,
  accountId: string,
  enabled: boolean,
): RepositoryClaudeAccounts {
  const account_ids = enabled
    ? [...current.account_ids.filter((id) => id !== accountId), accountId]
    : current.account_ids.filter((id) => id !== accountId);
  const default_account_id =
    !enabled && current.default_account_id === accountId ? null : current.default_account_id;
  return { account_ids, default_account_id };
}

/** Repository settings: which Claude accounts this repository's workspaces
 *  may use, and which one they use unless they pick another. */
export function RepoClaudeAccountsSection({ repoId }: { repoId: string }) {
  const { t } = useTranslation("settings");
  const accounts = useAppStore((s) => s.claudeAccounts);
  const revision = useAppStore((s) => s.claudeAccountsRevision);
  const loadClaudeAccounts = useAppStore((s) => s.loadClaudeAccounts);
  const claudeAccountsChanged = useAppStore((s) => s.claudeAccountsChanged);
  const addToast = useAppStore((s) => s.addToast);
  const [assignment, setAssignment] = useState<RepositoryClaudeAccounts | null>(null);

  useEffect(() => {
    void loadClaudeAccounts();
  }, [loadClaudeAccounts]);

  useEffect(() => {
    let cancelled = false;
    getRepositoryClaudeAccounts(repoId)
      .then((value) => {
        if (!cancelled) setAssignment(value);
      })
      .catch((err) => console.error("Failed to load repository Claude accounts:", err));
    return () => {
      cancelled = true;
    };
  }, [repoId, revision]);

  const save = async (next: RepositoryClaudeAccounts) => {
    const previous = assignment;
    setAssignment(next);
    try {
      await setRepositoryClaudeAccounts(repoId, next.account_ids, next.default_account_id);
      await claudeAccountsChanged();
    } catch (err) {
      console.error("Failed to save repository Claude accounts:", err);
      setAssignment(previous);
      addToast(t("repo_claude_accounts_save_failed"));
    }
  };

  if (!assignment) return null;

  const enabledAccounts = accounts.filter((a) => assignment.account_ids.includes(a.id));

  return (
    <div className={styles.fieldGroup}>
      <div className={styles.fieldLabel}>{t("repo_claude_accounts_label")}</div>
      {accounts.length === 0 ? (
        <div className={styles.fieldHint}>{t("repo_claude_accounts_none")}</div>
      ) : (
        <>
          {accounts.map((account) => (
            <label key={account.id} className={styles.autoRunLabel}>
              <input
                type="checkbox"
                checked={assignment.account_ids.includes(account.id)}
                onChange={(e) =>
                  void save(toggleRepositoryAccount(assignment, account.id, e.target.checked))
                }
              />
              {account.label}
            </label>
          ))}
          <label className={styles.autoRunLabel}>
            {t("repo_claude_accounts_default")}
            <select
              className={styles.select}
              value={assignment.default_account_id ?? ""}
              onChange={(e) =>
                void save({ ...assignment, default_account_id: e.target.value || null })
              }
            >
              <option value="">{t("repo_claude_accounts_system_login")}</option>
              {enabledAccounts.map((account) => (
                <option key={account.id} value={account.id}>
                  {account.label}
                </option>
              ))}
            </select>
          </label>
          <div className={styles.fieldHint}>{t("repo_claude_accounts_desc")}</div>
        </>
      )}
    </div>
  );
}
