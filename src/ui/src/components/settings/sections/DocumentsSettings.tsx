import { useCallback, useEffect, useId, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import {
  getDocumentsSettings,
  setDocumentsCdnAllowlist,
  setDocumentsClaudeArtifactsMode,
  setDocumentsEnabled,
  type ClaudeArtifactsMode,
  type DocumentsSettings as DocumentsSettingsState,
} from "../../../services/tauri";
import { Button, Icon } from "../../ui";
import { SettingRow, SettingToggle } from "../SettingRow";
import { isKeyModified } from "../registry";
import { checkCdnHost, unavailableReasonKey } from "./documentsSettingsLogic";
import styles from "../Settings.module.css";
import local from "./DocumentsSettings.module.css";

const MODES = [
  { value: "prefer_documents", labelKey: "documents_mode_prefer" },
  { value: "agent_chooses", labelKey: "documents_mode_agent_chooses" },
  { value: "artifacts_off", labelKey: "documents_mode_off" },
] as const satisfies readonly { value: ClaudeArtifactsMode; labelKey: string }[];

export function DocumentsSettings() {
  const { t } = useTranslation("settings");
  const [state, setState] = useState<DocumentsSettingsState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [draftError, setDraftError] = useState<string | null>(null);
  const draftErrorId = useId();

  const load = useCallback(() => {
    getDocumentsSettings()
      .then(setState)
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(load, [load]);

  const run = async (action: () => Promise<unknown>) => {
    try {
      setError(null);
      await action();
    } catch (e) {
      setError(String(e));
    } finally {
      load();
    }
  };

  if (!state) {
    return (
      <div>
        <h2 className={styles.sectionTitle}>{t("documents_title")}</h2>
        {error && <div className={styles.error}>{error}</div>}
      </div>
    );
  }

  const toggleEnabled = () => run(() => setDocumentsEnabled(!state.enabled));
  const saveHosts = (hosts: string[]) => run(() => setDocumentsCdnAllowlist(hosts));
  const saveMode = (mode: ClaudeArtifactsMode) => run(() => setDocumentsClaudeArtifactsMode(mode));

  const addHost = async (e: FormEvent) => {
    e.preventDefault();
    const check = checkCdnHost(draft, state.cdn_allowlist);
    if (!check.ok) {
      setDraftError(t(`documents_cdn_error_${check.error}`));
      return;
    }
    try {
      setError(null);
      await setDocumentsCdnAllowlist([...state.cdn_allowlist, check.host]);
      setDraft("");
      setDraftError(null);
    } catch (err) {
      // The core is the authority: show its message, keep the draft.
      setDraftError(String(err));
    } finally {
      load();
    }
  };

  const modesDisabled = !state.enabled || !state.available;
  const unavailable = !state.available;

  return (
    <div>
      <h2 className={styles.sectionTitle}>{t("documents_title")}</h2>

      {error && <div className={styles.error}>{error}</div>}

      <SettingRow
        id="documents-enabled"
        label={t("documents_enabled")}
        description={unavailable ? t(unavailableReasonKey(state.unavailable_reason)) : t("documents_enabled_desc")}
        labelText={t("documents_enabled")}
        modified={isKeyModified("documents_enabled", String(state.enabled))}
        onReset={() => {
          if (!state.enabled) void toggleEnabled();
        }}
      >
        <SettingToggle
          checked={state.enabled && state.available}
          label={t("documents_enabled")}
          disabled={unavailable}
          onChange={() => void toggleEnabled()}
        />
      </SettingRow>

      <SettingRow
        id="documents-cdn-allowlist"
        stacked
        label={t("documents_cdn")}
        description={t("documents_cdn_desc")}
        labelText={t("documents_cdn")}
        modified={isKeyModified("documents_cdn_allowlist", JSON.stringify(state.cdn_allowlist))}
        onReset={() => {
          setDraft("");
          setDraftError(null);
          void saveHosts(state.default_cdn_allowlist);
        }}
      >
        <ul className={local.chips} aria-label={t("documents_cdn")}>
          {state.cdn_allowlist.map((host) => (
            <li key={host} className={local.chipItem}>
              <span>{host}</span>
              <button
                type="button"
                className={local.chipRemove}
                aria-label={t("documents_cdn_remove", { host })}
                onClick={() => void saveHosts(state.cdn_allowlist.filter((h) => h !== host))}
              >
                <Icon name="close" size={12} />
              </button>
            </li>
          ))}
        </ul>
        <form className={local.addForm} onSubmit={(e) => void addHost(e)} noValidate>
          <input
            className={`${styles.input} ${local.addInput}`}
            type="text"
            value={draft}
            placeholder={t("documents_cdn_placeholder")}
            aria-label={t("documents_cdn_add_label")}
            aria-invalid={draftError !== null}
            aria-describedby={draftError ? draftErrorId : undefined}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            onChange={(e) => {
              setDraft(e.target.value);
              setDraftError(null);
            }}
          />
          <Button type="submit" size="sm">
            {t("documents_cdn_add")}
          </Button>
        </form>
        {draftError && (
          <div id={draftErrorId} className={local.fieldError} role="alert">
            {draftError}
          </div>
        )}
      </SettingRow>

      <SettingRow
        id="documents-claude-artifacts"
        stacked
        label={t("documents_mode")}
        description={modesDisabled ? t("documents_mode_disabled_hint") : t("documents_mode_desc")}
        labelText={t("documents_mode")}
        modified={isKeyModified("documents_claude_artifacts_mode", state.claude_artifacts_mode)}
        onReset={() => void saveMode("prefer_documents")}
      >
        <div className={local.modeGroup} role="radiogroup" aria-label={t("documents_mode")}>
          {MODES.map((m) => (
            <label key={m.value} className={styles.radioLabel}>
              <input
                type="radio"
                name="documents-claude-artifacts"
                checked={state.claude_artifacts_mode === m.value}
                disabled={modesDisabled}
                onChange={() => void saveMode(m.value)}
              />
              <span>{t(m.labelKey)}</span>
            </label>
          ))}
        </div>
      </SettingRow>
    </div>
  );
}
