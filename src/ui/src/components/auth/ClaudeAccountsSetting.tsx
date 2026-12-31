import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  createClaudeAccount,
  deleteClaudeAccount,
  getClaudeAuthStatus,
  renameClaudeAccount,
  type ClaudeAccount,
  type ClaudeAuthStatus,
} from "../../services/tauri";
import i18n from "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import { Button, Icon } from "../ui";
import { cleanClaudeAuthError, useClaudeAuthLogin } from "./claudeAuth";
import { ClaudeAuthCodeForm } from "./ClaudeAuthCodeForm";
import { ClaudeModelAccessStatus } from "./ClaudeModelAccessStatus";
import styles from "../settings/Settings.module.css";

/**
 * Settings › Models card for Claudette's extra Claude accounts. Each one
 * signs in inside its own Claude config dir; repositories then choose which
 * ones their workspaces may use (Repository settings).
 */
export function ClaudeAccountsSetting() {
  const { t } = useTranslation("settings");
  const accounts = useAppStore((s) => s.claudeAccounts);
  const loadClaudeAccounts = useAppStore((s) => s.loadClaudeAccounts);
  const claudeAccountsChanged = useAppStore((s) => s.claudeAccountsChanged);
  const addToast = useAppStore((s) => s.addToast);
  const [adding, setAdding] = useState(false);
  const [newLabel, setNewLabel] = useState("");

  useEffect(() => {
    void loadClaudeAccounts();
  }, [loadClaudeAccounts]);

  const add = async () => {
    const label = newLabel.trim();
    if (!label) return;
    try {
      await createClaudeAccount(label);
      setNewLabel("");
      setAdding(false);
      await claudeAccountsChanged();
    } catch (err) {
      console.error("Failed to add Claude account:", err);
      addToast(t("claude_accounts_create_failed"));
    }
  };

  return (
    <div className={styles.settingRow}>
      <div className={styles.settingInfo}>
        <div className={styles.settingLabel}>{t("claude_accounts_label")}</div>
        <div className={styles.settingDescription}>{t("claude_accounts_desc")}</div>
        {accounts.length === 0 && !adding && (
          <div className={styles.authInlineStatus}>{t("claude_accounts_empty")}</div>
        )}
        {accounts.map((account) => (
          <ClaudeAccountRow key={account.id} account={account} />
        ))}
        {adding && (
          <form
            className={styles.inlineControl}
            onSubmit={(e) => {
              e.preventDefault();
              void add();
            }}
          >
            <input
              className={styles.input}
              value={newLabel}
              autoFocus
              maxLength={80}
              placeholder={t("claude_accounts_name_placeholder")}
              aria-label={t("claude_accounts_name_placeholder")}
              onChange={(e) => setNewLabel(e.target.value)}
            />
            <Button type="submit" size="sm" disabled={!newLabel.trim()}>
              {t("claude_accounts_create")}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setAdding(false);
                setNewLabel("");
              }}
            >
              {t("claude_accounts_cancel")}
            </Button>
          </form>
        )}
      </div>
      <div className={styles.settingControl}>
        {!adding && (
          <Button size="sm" icon={<Icon name="add" size={14} />} onClick={() => setAdding(true)}>
            {t("claude_accounts_add")}
          </Button>
        )}
      </div>
    </div>
  );
}

type StatusCheck =
  | { status: "checking" }
  | { status: "ready"; value: ClaudeAuthStatus }
  | { status: "error"; error: string };

function ClaudeAccountRow({ account }: { account: ClaudeAccount }) {
  const { t } = useTranslation("settings");
  const claudeAccountsChanged = useAppStore((s) => s.claudeAccountsChanged);
  const addToast = useAppStore((s) => s.addToast);
  const [statusCheck, setStatusCheck] = useState<StatusCheck>({ status: "checking" });
  const [renaming, setRenaming] = useState(false);
  const [label, setLabel] = useState(account.label);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [removing, setRemoving] = useState(false);

  const refreshStatus = useCallback(
    async (validate = false): Promise<ClaudeAuthStatus | null> => {
      setStatusCheck({ status: "checking" });
      try {
        const value = await getClaudeAuthStatus(validate, { accountId: account.id });
        setStatusCheck({ status: "ready", value });
        return value;
      } catch (e) {
        setStatusCheck({ status: "error", error: String(e) });
        return null;
      }
    },
    [account.id],
  );

  const { authState, startAuthLogin, cancelAuthLogin, submitAuthCode } =
    useClaudeAuthLogin({
      accountId: account.id,
      onSuccess: async () => {
        const value = await refreshStatus(true);
        if (value?.state !== "signed_in" || !value.verified) {
          throw new Error(value?.message ?? i18n.t("modals:auth_verify_failed"));
        }
      },
    });

  useEffect(() => {
    void refreshStatus();
  }, [refreshStatus]);

  // Two-step remove: the first click arms, a second within 3s confirms.
  useEffect(() => {
    if (!confirmRemove) return;
    const id = window.setTimeout(() => setConfirmRemove(false), 3000);
    return () => window.clearTimeout(id);
  }, [confirmRemove]);

  const saveRename = async () => {
    const next = label.trim();
    if (!next || next === account.label) {
      setRenaming(false);
      setLabel(account.label);
      return;
    }
    try {
      await renameClaudeAccount(account.id, next);
      setRenaming(false);
      await claudeAccountsChanged();
    } catch (err) {
      console.error("Failed to rename Claude account:", err);
      addToast(String(err));
    }
  };

  const remove = async () => {
    setRemoving(true);
    try {
      await deleteClaudeAccount(account.id);
      await claudeAccountsChanged();
    } catch (err) {
      console.error("Failed to remove Claude account:", err);
      addToast(t("claude_accounts_remove_failed"));
      setRemoving(false);
    }
  };

  const renderStatus = () => {
    if (authState.status === "running") {
      return (
        <div className={styles.authInlineStatus}>
          {t("auth_signing_in_hint")}
          {authState.manualUrl && (
            <>
              {" "}
              <a
                className={styles.usageManageLink}
                href={authState.manualUrl}
                target="_blank"
                rel="noreferrer"
              >
                {t("auth_manual_url")}
              </a>
              <ClaudeAuthCodeForm onSubmit={submitAuthCode} />
            </>
          )}
        </div>
      );
    }
    if (authState.status === "error") {
      return (
        <div className={styles.authInlineError}>{cleanClaudeAuthError(authState.error)}</div>
      );
    }
    if (statusCheck.status === "checking") {
      return <div className={styles.authInlineStatus}>{t("claude_accounts_checking")}</div>;
    }
    if (statusCheck.status === "error") {
      return (
        <div className={styles.authInlineError}>{cleanClaudeAuthError(statusCheck.error)}</div>
      );
    }
    if (statusCheck.value.state === "signed_in") {
      return (
        <div className={styles.authInlineSuccess}>
          {statusCheck.value.email
            ? t("claude_accounts_signed_in_as", { email: statusCheck.value.email })
            : t("claude_accounts_signed_in")}
        </div>
      );
    }
    return <div className={styles.authInlineStatus}>{t("claude_accounts_signed_out")}</div>;
  };

  const signedIn = statusCheck.status === "ready" && statusCheck.value.state === "signed_in";

  return (
    <div className={styles.backendForm}>
      <div className={styles.inlineControl}>
        {renaming ? (
          <form
            className={styles.inlineControl}
            onSubmit={(e) => {
              e.preventDefault();
              void saveRename();
            }}
          >
            <input
              className={styles.input}
              value={label}
              autoFocus
              maxLength={80}
              aria-label={t("claude_accounts_rename")}
              onChange={(e) => setLabel(e.target.value)}
            />
            <Button type="submit" size="sm">
              {t("claude_accounts_save")}
            </Button>
          </form>
        ) : (
          <div className={styles.settingLabel}>{account.label}</div>
        )}
      </div>
      {renderStatus()}
      {signedIn && <ClaudeModelAccessStatus accountId={account.id} />}
      <div className={styles.inlineControl}>
        {authState.status === "running" ? (
          <Button size="sm" variant="ghost" icon={<Icon name="close" size={14} />} onClick={cancelAuthLogin}>
            {t("auth_cancel")}
          </Button>
        ) : (
          <>
            <button
              className={styles.iconBtn}
              onClick={() => void refreshStatus(true)}
              disabled={statusCheck.status === "checking"}
              title={t("auth_refresh_status")}
              aria-label={t("auth_refresh_status")}
            >
              <Icon name="refresh" size={14} />
            </button>
            <Button size="sm" icon={<Icon name="sign-in" size={14} />} onClick={() => void startAuthLogin()}>
              {signedIn ? t("auth_reauthenticate") : t("auth_sign_in")}
            </Button>
          </>
        )}
        {!renaming && (
          <Button size="sm" variant="ghost" onClick={() => setRenaming(true)}>
            {t("claude_accounts_rename")}
          </Button>
        )}
        <Button
          size="sm"
          variant={confirmRemove ? "destructive" : "ghost"}
          disabled={removing}
          onClick={() => (confirmRemove ? void remove() : setConfirmRemove(true))}
        >
          {t("claude_accounts_remove")}
        </Button>
      </div>
      {confirmRemove && (
        <div className={styles.authInlineStatus}>
          {t("claude_accounts_remove_confirm", { name: account.label })}
        </div>
      )}
    </div>
  );
}
