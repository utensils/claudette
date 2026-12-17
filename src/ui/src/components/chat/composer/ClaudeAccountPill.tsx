import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon, MenuItem, MenuSection, MenuSurface } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import {
  setWorkspaceClaudeAccount,
  type WorkspaceClaudeAccountChoice,
} from "../../../services/tauri";
import {
  buildClaudeAccountMenuOptions,
  claudeAccountLabel,
  useWorkspaceClaudeAccount,
} from "../../auth/claudeAccountChoice";
import { ToolbarPill } from "./ToolbarPill";
import styles from "./ClaudeAccountPill.module.css";

interface ClaudeAccountPillProps {
  sessionId: string;
  workspaceId: string;
  repoId: string | null;
  disabled: boolean;
}

/**
 * Which Claude account the workspace runs as. Shown only when the
 * repository has extra accounts enabled and the chat uses Claude Code's
 * own login, so nothing changes for anyone who hasn't set accounts up.
 */
export function ClaudeAccountPill({
  sessionId,
  workspaceId,
  repoId,
  disabled,
}: ClaudeAccountPillProps) {
  const { t } = useTranslation("chat");
  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  const provider = useAppStore(
    (s) => s.selectedModelProvider[sessionId] ?? "anthropic",
  );
  const accounts = useAppStore((s) => s.claudeAccounts);
  const loadClaudeAccounts = useAppStore((s) => s.loadClaudeAccounts);
  const claudeAccountsChanged = useAppStore((s) => s.claudeAccountsChanged);
  const { repo, workspace } = useWorkspaceClaudeAccount(workspaceId, repoId);

  useEffect(() => {
    void loadClaudeAccounts();
  }, [loadClaudeAccounts]);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  if (provider !== "anthropic" || !repo || !workspace || repo.account_ids.length === 0) {
    return null;
  }

  const systemLogin = t("claude_account_system_login");
  const label = claudeAccountLabel(accounts, workspace.effectiveAccountId, systemLogin);
  const options = buildClaudeAccountMenuOptions(accounts, repo, workspace.choice);

  const choose = async (choice: WorkspaceClaudeAccountChoice) => {
    setOpen(false);
    try {
      await setWorkspaceClaudeAccount(workspaceId, choice);
      await claudeAccountsChanged();
    } catch (err) {
      console.error("Failed to set the workspace's Claude account:", err);
      useAppStore.getState().addToast(t("claude_account_switch_failed"));
    }
  };

  return (
    <div ref={wrapRef} className={styles.wrap}>
      <ToolbarPill
        icon={<Icon name="key" size={14} />}
        label={label}
        chevron
        onClick={() => setOpen((v) => !v)}
        ariaExpanded={open}
        ariaHasPopup="menu"
        disabled={disabled}
        title={t("claude_account_pill_title")}
      />
      {open && (
        <MenuSurface
          className={styles.menu}
          focusOnOpen
          onClose={() => setOpen(false)}
          aria-label={t("claude_account_pill_title")}
        >
          <MenuSection title={t("claude_account_menu_title")}>
            {options.map((option) => (
              <MenuItem
                key={option.key}
                aria-current={option.selected || undefined}
                icon={
                  <Icon
                    name="check"
                    size={14}
                    className={option.selected ? styles.checkSelected : styles.check}
                  />
                }
                description={
                  option.key === "inherit"
                    ? claudeAccountLabel(accounts, option.accountId, systemLogin)
                    : undefined
                }
                onSelect={() => void choose(option.choice)}
              >
                {option.key === "inherit"
                  ? t("claude_account_repo_default")
                  : claudeAccountLabel(accounts, option.accountId, systemLogin)}
              </MenuItem>
            ))}
          </MenuSection>
          <div className={styles.hint}>{t("claude_account_switch_hint")}</div>
        </MenuSurface>
      )}
    </div>
  );
}
