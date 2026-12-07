import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  saveAgentBackend,
  type AgentBackendConfig,
} from "../../../services/tauri/agentBackends";
import styles from "../Settings.module.css";

export interface AcpPreset {
  id: string;
  label: string;
  command: string;
  args: string[];
}

export const ACP_PRESETS: readonly AcpPreset[] = [
  { id: "gemini-cli", label: "Gemini CLI", command: "gemini", args: ["--experimental-acp"] },
  { id: "goose", label: "Goose", command: "goose", args: ["acp"] },
  { id: "opencode", label: "OpenCode", command: "opencode", args: ["acp"] },
];

export function parseAcpArgs(raw: string): string[] {
  return raw
    .split(/\s+/)
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
}

export function buildCustomAcpBackend(params: {
  label: string;
  command: string;
  args: string[];
  existingIds: readonly string[];
}): AgentBackendConfig {
  const label = params.label.trim();
  const slug =
    label
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "agent";
  const baseId = `acp-${slug}`;
  let id = baseId;
  let suffix = 2;
  while (params.existingIds.includes(id)) {
    id = `${baseId}-${suffix}`;
    suffix += 1;
  }
  return {
    id,
    label,
    kind: "custom_acp",
    base_url: null,
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [],
    auth_ref: null,
    capabilities: {
      thinking: true,
      effort: true,
      fast_mode: false,
      one_m_context: false,
      tools: true,
      vision: true,
    },
    context_window_default: 200_000,
    model_discovery: true,
    has_secret: false,
    command: params.command.trim(),
    args: params.args,
  };
}

export function AcpBackendAddForm({
  existingIds,
  onSaved,
}: {
  existingIds: readonly string[];
  onSaved: (backends: AgentBackendConfig[]) => void;
}) {
  const { t } = useTranslation("settings");
  const [open, setOpen] = useState(false);
  const [label, setLabel] = useState("");
  const [command, setCommand] = useState("");
  const [argsText, setArgsText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const reset = () => {
    setLabel("");
    setCommand("");
    setArgsText("");
    setError(null);
    setOpen(false);
  };

  const applyPreset = (preset: AcpPreset) => {
    setLabel(preset.label);
    setCommand(preset.command);
    setArgsText(preset.args.join(" "));
    setError(null);
  };

  const submit = async () => {
    const trimmedLabel = label.trim();
    const trimmedCommand = command.trim();
    if (!trimmedLabel || !trimmedCommand) {
      setError(t("models_acp_add_required"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next = buildCustomAcpBackend({
        label: trimmedLabel,
        command: trimmedCommand,
        args: parseAcpArgs(argsText),
        existingIds,
      });
      const saved = await saveAgentBackend(next);
      onSaved(saved);
      reset();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (!open) {
    return (
      <div className={styles.settingRow}>
        <div className={styles.settingInfo}>
          <div className={styles.settingLabel}>{t("models_acp_add_title")}</div>
          <div className={styles.settingDescription}>{t("models_acp_add_desc")}</div>
        </div>
        <div className={styles.settingControl}>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={() => setOpen(true)}
          >
            {t("models_acp_add_button")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className={styles.backendCard}>
      <div className={styles.settingInfo}>
        <div className={styles.settingLabel}>{t("models_acp_add_title")}</div>
        <div className={styles.settingDescription}>{t("models_acp_add_desc")}</div>
        {error && (
          <div className={styles.backendError} role="alert">
            {error}
          </div>
        )}
        <div className={styles.modelChipList}>
          {ACP_PRESETS.map((preset) => (
            <button
              key={preset.id}
              type="button"
              className={styles.iconBtn}
              onClick={() => applyPreset(preset)}
            >
              {preset.label}
            </button>
          ))}
        </div>
        <div className={styles.backendForm}>
          <label className={styles.backendField}>
            <span className={styles.backendFieldLabel}>{t("models_acp_name_label")}</span>
            <input
              className={styles.input}
              value={label}
              placeholder={t("models_acp_name_placeholder")}
              onChange={(e) => setLabel(e.target.value)}
            />
          </label>
          <label className={styles.backendField}>
            <span className={styles.backendFieldLabel}>{t("models_acp_command_label")}</span>
            <input
              className={styles.input}
              value={command}
              placeholder={t("models_acp_command_placeholder")}
              onChange={(e) => setCommand(e.target.value)}
            />
          </label>
          <label className={styles.backendField}>
            <span className={styles.backendFieldLabel}>{t("models_acp_args_label")}</span>
            <input
              className={styles.input}
              value={argsText}
              placeholder={t("models_acp_args_placeholder")}
              onChange={(e) => setArgsText(e.target.value)}
            />
          </label>
        </div>
      </div>
      <div className={styles.settingControl}>
        <div className={styles.backendActions}>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={() => void submit()}
            disabled={busy}
          >
            {t("models_acp_add_submit")}
          </button>
          <button
            type="button"
            className={styles.iconBtn}
            onClick={reset}
            disabled={busy}
          >
            {t("models_acp_add_cancel")}
          </button>
        </div>
      </div>
    </div>
  );
}
