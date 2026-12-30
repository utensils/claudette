import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AUTH_SETTINGS_FOCUS,
  cleanClaudeAuthError,
  useClaudeAuthLogin,
  useClaudeAuthRecovery,
} from "./claudeAuth";
import { ClaudeAuthCodeForm } from "./ClaudeAuthCodeForm";
import { ClaudeModelAccessStatus } from "./ClaudeModelAccessStatus";
import {
  getClaudeAuthStatus,
  type AgentBackendConfig,
  type ClaudeAuthStatus,
} from "../../services/tauri";
import i18n from "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import { WorkspaceNamingModelField } from "../settings/WorkspaceNamingModelField";
import styles from "../settings/Settings.module.css";
import { Icon } from "../ui";

type AuthStatusCheck =
  | { status: "checking" }
  | { status: "ready"; value: ClaudeAuthStatus }
  | { status: "error"; error: string };

interface ClaudeCodeAuthSettingProps {
  anthropicBackend?: AgentBackendConfig;
  namingModel?: string;
  onNamingModelChange?: (model: string) => void;
}

export function ClaudeCodeAuthSetting({
  anthropicBackend,
  namingModel = "",
  onNamingModelChange,
}: ClaudeCodeAuthSettingProps = {}) {
  const { t } = useTranslation("settings");
  const settingsFocus = useAppStore((s) => s.settingsFocus);
  const clearSettingsFocus = useAppStore((s) => s.clearSettingsFocus);
  const claudeAuthFailure = useAppStore((s) => s.claudeAuthFailure);
  const { applyAuthStatusRecovery } = useClaudeAuthRecovery();
  const rowRef = useRef<HTMLDivElement>(null);
  const [isFocused, setIsFocused] = useState(false);
  const [statusCheck, setStatusCheck] = useState<AuthStatusCheck>({
    status: "checking",
  });

  const setClaudeAuthMethod = useAppStore((s) => s.setClaudeAuthMethod);
  const refreshStatus = useCallback(
    async (validate = false): Promise<ClaudeAuthStatus | null> => {
      setStatusCheck({ status: "checking" });
      try {
        const value = await getClaudeAuthStatus(validate);
        applyAuthStatusRecovery(value, validate);
        setStatusCheck({ status: "ready", value });
        // Mirror the latest auth method into the slice so the model
        // picker's Pi/anthropic hide reacts to login / logout in
        // real time without waiting for the next app restart.
        setClaudeAuthMethod(value.loggedIn ? value.authMethod : null);
        return value;
      } catch (e) {
        setStatusCheck({ status: "error", error: String(e) });
        return null;
      }
    },
    [applyAuthStatusRecovery, setClaudeAuthMethod],
  );

  const { authState, startAuthLogin, cancelAuthLogin, submitAuthCode } =
    useClaudeAuthLogin({
      onSuccess: async () => {
        const value = await refreshStatus(true);
        if (value?.state !== "signed_in" || !value.verified) {
          throw new Error(
            value?.message ?? i18n.t("modals:auth_verify_failed"),
          );
        }
      },
    });

  const renderAuthCodeForm = () => {
    if (authState.status !== "running" || !authState.manualUrl) {
      return null;
    }
    return <ClaudeAuthCodeForm onSubmit={submitAuthCode} />;
  };

  useEffect(() => {
    void refreshStatus();
  }, [refreshStatus]);

  useEffect(() => {
    if (settingsFocus !== AUTH_SETTINGS_FOCUS) return;
    const frame = requestAnimationFrame(() => {
      rowRef.current?.scrollIntoView({ block: "center", behavior: "smooth" });
      setIsFocused(true);
      clearSettingsFocus();
    });
    const timer = window.setTimeout(() => setIsFocused(false), 2400);
    return () => {
      cancelAnimationFrame(frame);
      window.clearTimeout(timer);
    };
  }, [clearSettingsFocus, settingsFocus]);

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
            </>
          )}
          {renderAuthCodeForm()}
        </div>
      );
    }
    if (authState.status === "success") {
      return <div className={styles.authInlineSuccess}>{t("auth_success")}</div>;
    }
    if (authState.status === "error") {
      return (
        <div className={styles.authInlineError}>
          {cleanClaudeAuthError(authState.error)}
        </div>
      );
    }
    if (claudeAuthFailure) {
      return (
        <div className={styles.authInlineError}>
          {t("auth_status_last_failure")}{" "}
          {cleanClaudeAuthError(claudeAuthFailure.error)}
        </div>
      );
    }
    if (statusCheck.status === "checking") {
      return (
        <div className={styles.authInlineStatus}>
          {t("auth_status_checking")}
        </div>
      );
    }
    if (statusCheck.status === "error") {
      return (
        <div className={styles.authInlineError}>
          {cleanClaudeAuthError(statusCheck.error)}
        </div>
      );
    }
    if (statusCheck.value.state === "signed_in") {
      return (
        <div className={styles.authInlineSuccess}>
          {statusCheck.value.verified
            ? t("auth_status_verified")
            : t("auth_status_signed_in")}
        </div>
      );
    }
    if (statusCheck.value.state === "signed_out") {
      return (
        <div className={styles.authInlineError}>
          {statusCheck.value.message
            ? cleanClaudeAuthError(statusCheck.value.message)
            : t("auth_status_signed_out")}
        </div>
      );
    }
    return (
      <div className={styles.authInlineStatus}>
        {statusCheck.value.message
          ? cleanClaudeAuthError(statusCheck.value.message)
          : t("auth_status_unknown")}
      </div>
    );
  };

  return (
    <div
      ref={rowRef}
      className={`${styles.settingRow} ${isFocused ? styles.authFocusRow : ""}`}
    >
      <div className={styles.settingInfo}>
        <div className={styles.settingLabel}>{t("auth_setting_label")}</div>
        <div className={styles.settingDescription}>
          {t("auth_setting_desc")}
        </div>
        {renderStatus()}
        {statusCheck.status === "ready" && statusCheck.value.state === "signed_in" && (
          <ClaudeModelAccessStatus accountId={null} />
        )}
        {anthropicBackend && onNamingModelChange && (
          <div className={styles.backendForm}>
            <WorkspaceNamingModelField
              backend={anthropicBackend}
              value={namingModel}
              onChange={onNamingModelChange}
            />
          </div>
        )}
      </div>
      <div className={styles.settingControl}>
        {authState.status === "running" ? (
          <button className={styles.iconBtn} onClick={cancelAuthLogin}>
            <Icon name="close" size={14} /> {t("auth_cancel")}
          </button>
        ) : (
          <div className={styles.inlineControl}>
            <button
              className={styles.iconBtn}
              onClick={() => void refreshStatus(true)}
              disabled={statusCheck.status === "checking"}
              title={t("auth_refresh_status")}
              aria-label={t("auth_refresh_status")}
            >
              <Icon name="refresh" size={14} />
            </button>
            <button
              className={styles.iconBtn}
              onClick={() => {
                void startAuthLogin();
              }}
            >
              <Icon name="sign-in" size={14} />{" "}
              {statusCheck.status === "ready" && statusCheck.value.state === "signed_in"
                ? t("auth_reauthenticate")
                : t("auth_sign_in")}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
