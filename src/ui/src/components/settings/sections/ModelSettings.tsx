import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  deleteAgentBackend,
  deleteAppSetting,
  getAppSetting,
  launchAntigravityLogin,
  launchCodexLogin,
  listAgentBackends,
  listAppSettingsWithPrefix,
  refreshAgentBackendModels,
  resetAgentSession,
  saveAgentBackend,
  saveAgentBackendSecret,
  setAppSetting,
  testAgentBackend,
} from "../../../services/tauri";
import type { AgentBackendConfig } from "../../../services/tauri";
import { isFastSupported, isEffortSupported } from "../../chat/modelCapabilities";
import {
  getReasoningLevels,
  normalizeReasoningLevel,
  reasoningVariantForModel,
} from "../../chat/reasoningControls";
import { resolveModelSelection } from "../../chat/modelRegistry";
import { useModelRegistry } from "../../chat/useModelRegistry";
import { useAppStore } from "../../../stores/useAppStore";
import { formatBackendError } from "../backendSettingsErrors";
import { AcpBackendAddForm, parseAcpArgs } from "./AcpBackendAddForm";
import { ApiEndpointsCard, type EndpointHeading } from "./ApiEndpointsCard";
import { groupBackendCards, isAddedApiEndpoint } from "../apiEndpoints";
import {
  planAlternativeBackendDisableCleanup,
  type AlternativeBackendCleanupPlan,
} from "../alternativeBackendCleanup";
import {
  ANTIGRAVITY_BACKEND,
  planAntigravityGateDisable,
  visibleProviderBackends,
} from "../backendGates";
import { SearchableSelect } from "../SearchableSelect";
import { normalizeDefaultsForModel } from "../defaultModelNormalization";
import {
  LEGACY_CODEX_BACKEND,
  LEGACY_NATIVE_CODEX_BACKEND,
  NATIVE_CODEX_BACKEND,
  planCodexBackendGateMigration,
  resolveCodexBackendMigrationModel,
} from "../codexBackendMigration";
import { shouldShowBackendTestButton } from "../agentBackendStartupRefresh";
import { BackendModelList } from "../BackendModelList";
import { EditableBackendName } from "../EditableBackendName";
import {
  DEFAULT_OPENAI_API_LABEL,
  OPENAI_API_BASE_URL,
  apiProtocolFromValue,
  apiProtocolValue,
  detectedApiProtocol,
  protocolIsSelectable,
  showsApiProtocol,
} from "../backendApiProtocol";
import { backendModelRows, supportsModelCuration } from "../backendModelSelection";
import { WorkspaceNamingModelField } from "../WorkspaceNamingModelField";
import {
  WORKSPACE_NAMING_MODEL_PREFIX,
  parseWorkspaceNamingModels,
  workspaceNamingModelKey,
} from "../workspaceNamingModel";
import { ClaudeCodeAuthSetting } from "../../auth/ClaudeCodeAuthSetting";
import { ClaudeAccountsSetting } from "../../auth/ClaudeAccountsSetting";
import { SettingGroup, SettingRow, SettingToggle } from "../SettingRow";
import { defaultBool, defaultOf, isKeyModified } from "../registry";
import styles from "../Settings.module.css";

const BACKEND_AUTO_DETECT_DISABLED_PREFIX = "agent_backend_auto_detect_disabled:";

function autoDetectDisabledKey(backendId: string) {
  return `${BACKEND_AUTO_DETECT_DISABLED_PREFIX}${backendId}`;
}

function normalizeBackendId(backendId: string) {
  return backendId === LEGACY_CODEX_BACKEND || backendId === LEGACY_NATIVE_CODEX_BACKEND
    ? NATIVE_CODEX_BACKEND
    : backendId;
}

/**
 * `defaults` is the "New chat defaults" page, `providers` is "Models and
 * providers"; `all` (the original single page) renders both.
 */
export type ModelSettingsPart = "all" | "defaults" | "providers";

export function ModelSettings({ part = "all" }: { part?: ModelSettingsPart } = {}) {
  const { t } = useTranslation("settings");
  const [defaultModel, setDefaultModel] = useState(defaultOf("default_model"));
  const [defaultBackend, setDefaultBackend] = useState(defaultOf("default_agent_backend"));
  const [defaultThinking, setDefaultThinking] = useState(false);
  const [defaultPlanMode, setDefaultPlanMode] = useState(defaultBool("default_plan_mode"));
  const [defaultFastMode, setDefaultFastMode] = useState(defaultBool("default_fast_mode"));
  const [defaultChrome, setDefaultChrome] = useState(defaultBool("default_chrome"));
  const [teamAgentSessionTabs, setTeamAgentSessionTabs] = useState(
    defaultBool("team_agent_session_tabs_enabled"),
  );
  const [defaultEffort, setDefaultEffort] = useState(defaultOf("default_effort"));
  const [defaultShowThinking, setDefaultShowThinking] = useState(
    defaultBool("default_show_thinking"),
  );
  const [namingModels, setNamingModels] = useState<Record<string, string>>({});
  const [error, setError] = useState<string | null>(null);
  // Tolerant-loader diagnostics: non-fatal warnings emitted when stored
  // backend entries have a `kind` this build doesn't recognize — i.e. a
  // newer build wrote them, or the user downgraded. The backend keeps
  // those entries as opaque passthrough, so the banner's job is only to
  // say they aren't active this session.
  // Kinds retired for good (`pi_sdk` / `lm_studio`) deliberately do NOT
  // land here: the loader drops them silently and purges them from
  // storage, because no future build will revive them.
  const [backendWarnings, setBackendWarnings] = useState<string[]>([]);
  const alternativeBackendsEnabled = useAppStore((s) => s.alternativeBackendsEnabled);
  const alternativeBackendsAvailable = useAppStore((s) => s.alternativeBackendsAvailable);
  const setAlternativeBackendsEnabled = useAppStore((s) => s.setAlternativeBackendsEnabled);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const setCodexEnabled = useAppStore((s) => s.setCodexEnabled);
  const antigravityEnabled = useAppStore((s) => s.antigravityEnabled);
  const setAntigravityEnabled = useAppStore((s) => s.setAntigravityEnabled);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const setAgentBackends = useAppStore((s) => s.setAgentBackends);
  const setDefaultAgentBackendId = useAppStore((s) => s.setDefaultAgentBackendId);

  useEffect(() => {
    getAppSetting("default_model")
      .then((val) => { if (val) setDefaultModel(val); })
      .catch(() => {});
    getAppSetting("default_agent_backend")
      .then((val) => {
        if (val) {
          const backendId = normalizeBackendId(val);
          setDefaultBackend(backendId);
          setDefaultAgentBackendId(backendId);
        }
      })
      .catch(() => {});
    listAgentBackends()
      .then((data) => {
        setAgentBackends(data.backends);
        setDefaultBackend(data.default_backend_id);
        setDefaultAgentBackendId(data.default_backend_id);
        setBackendWarnings(data.warnings ?? []);
      })
      .catch((e) => {
        // No longer silent: previously a `.catch(() => {})` here meant
        // a backend-settings parse failure left the Models panel
        // empty with zero diagnostics. The Rust loader is now
        // tolerant per-entry, so reaching this catch implies a
        // genuinely unrecoverable failure (DB open, top-level
        // command error). Surface it so the user can act.
        setError(`Failed to load agent backends: ${String(e)}`);
      });
    getAppSetting("default_thinking")
      .then((val) => setDefaultThinking(val === "true"))
      .catch(() => {});
    getAppSetting("default_plan_mode")
      .then((val) => setDefaultPlanMode(val === "true"))
      .catch(() => {});
    getAppSetting("default_fast_mode")
      .then((val) => setDefaultFastMode(val === "true"))
      .catch(() => {});
    getAppSetting("default_chrome")
      .then((val) => setDefaultChrome(val === "true"))
      .catch(() => {});
    getAppSetting("team_agent_session_tabs_enabled")
      .then((val) => setTeamAgentSessionTabs(val !== "false"))
      .catch(() => {});
    getAppSetting("default_effort")
      .then((val) => { if (val) setDefaultEffort(val); })
      .catch(() => {});
    getAppSetting("default_show_thinking")
      .then((val) => setDefaultShowThinking(val === "true"))
      .catch(() => {});
    listAppSettingsWithPrefix(WORKSPACE_NAMING_MODEL_PREFIX)
      .then((entries) => setNamingModels(parseWorkspaceNamingModels(entries)))
      .catch(() => {});
  }, [setAgentBackends, setDefaultAgentBackendId]);

  const handleNamingModelChange = useCallback(async (backendId: string, model: string) => {
    const trimmed = model.trim();
    const key = workspaceNamingModelKey(backendId);
    setNamingModels((prev) => {
      const next = { ...prev };
      if (trimmed) {
        next[backendId] = trimmed;
      } else {
        delete next[backendId];
      }
      return next;
    });
    try {
      setError(null);
      if (trimmed) {
        await setAppSetting(key, trimmed);
      } else {
        await deleteAppSetting(key);
      }
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const saveSetting = async (key: string, value: string) => {
    try {
      setError(null);
      await setAppSetting(key, value);
    } catch (e) {
      setError(String(e));
    }
  };

  // `useModelRegistry` keeps the default-model dropdown aligned with
  // every other selector — feature flags applied.
  const registry = useModelRegistry();
  const visibleBackends = useMemo(
    () =>
      visibleProviderBackends(agentBackends, {
        alternativeBackendsEnabled,
        codexEnabled,
        antigravityEnabled,
      }),
    [agentBackends, alternativeBackendsEnabled, codexEnabled, antigravityEnabled],
  );
  const anthropicBackend = useMemo(
    () => agentBackends.find((backend) => backend.id === "anthropic") ?? null,
    [agentBackends],
  );
  const defaultModelValue = `${defaultBackend}/${defaultModel}`;

  const handleModelChange = async (value: string) => {
    const [backendId, ...modelParts] = value.includes("/")
      ? value.split("/")
      : ["anthropic", value];
    const model = modelParts.join("/");
    const match = resolveModelSelection(registry, backendId === "anthropic" ? model : value);
    const nextBackend = match?.providerId ?? backendId;
    setDefaultModel(model);
    setDefaultBackend(nextBackend);
    setDefaultAgentBackendId(nextBackend);
    await saveSetting("default_model", model);
    await saveSetting("default_agent_backend", nextBackend);
    // Keep effort and fast mode valid for the new model.
    const next = normalizeDefaultsForModel(model, match, {
      effort: defaultEffort,
      fastMode: defaultFastMode,
    });
    if (next.fastMode !== defaultFastMode) {
      setDefaultFastMode(next.fastMode);
      await saveSetting("default_fast_mode", String(next.fastMode));
    }
    if (next.effort !== defaultEffort) {
      setDefaultEffort(next.effort);
      await saveSetting("default_effort", next.effort);
    }
  };

  const handleThinkingChange = async (val: string) => {
    const enabled = val === "true";
    setDefaultThinking(enabled);
    await saveSetting("default_thinking", String(enabled));
  };

  const handleEffortChange = async (level: string) => {
    setDefaultEffort(level);
    await saveSetting("default_effort", level);
  };

  const handleToggle = (
    current: boolean,
    setter: (v: boolean) => void,
    key: string,
  ) => async () => {
    const next = !current;
    setter(next);
    try {
      setError(null);
      await setAppSetting(key, String(next));
    } catch (e) {
      setter(!next);
      setError(String(e));
    }
  };

  const resetAlternativeBackendSelections = async () => {
    const [
      defaultModelSetting,
      defaultBackendSetting,
      sessionModels,
      sessionProviders,
    ] = await Promise.all([
      getAppSetting("default_model"),
      getAppSetting("default_agent_backend"),
      listAppSettingsWithPrefix("model:"),
      listAppSettingsWithPrefix("model_provider:"),
    ]);
    const store = useAppStore.getState();
    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: defaultModelSetting,
      defaultBackend: defaultBackendSetting,
      sessionModels,
      sessionProviders,
      selectedModels: store.selectedModel,
      selectedProviders: store.selectedModelProvider,
    });
    await applyBackendResetPlan(plan);
  };

  // Move the default and the listed sessions back to Claude Code.
  const applyBackendResetPlan = async (plan: AlternativeBackendCleanupPlan) => {
    const store = useAppStore.getState();
    if (plan.resetDefault) {
      await setAppSetting("default_model", plan.defaultModel);
      await setAppSetting("default_agent_backend", plan.defaultBackend);
      setDefaultModel(plan.defaultModel);
      setDefaultBackend(plan.defaultBackend);
      setDefaultAgentBackendId(plan.defaultBackend);
    }

    for (const sessionId of plan.sessionIds) {
      store.setSelectedModel(sessionId, plan.defaultModel, plan.defaultBackend);
      await setAppSetting(`model:${sessionId}`, plan.defaultModel);
      await setAppSetting(`model_provider:${sessionId}`, plan.defaultBackend);
      await resetAgentSession(sessionId);
      store.clearAgentQuestion(sessionId);
      store.clearPlanApproval(sessionId);
      store.clearAgentApproval(sessionId);
    }
  };

  const resetAntigravitySelections = async () => {
    const [defaultBackendSetting, sessionProviders] = await Promise.all([
      getAppSetting("default_agent_backend"),
      listAppSettingsWithPrefix("model_provider:"),
    ]);
    await applyBackendResetPlan(
      planAntigravityGateDisable({
        defaultBackend: defaultBackendSetting,
        sessionProviders,
        selectedProviders: useAppStore.getState().selectedModelProvider,
      }),
    );
  };

  const handleAlternativeBackendsToggle = async () => {
    if (!alternativeBackendsAvailable) return;
    const next = !alternativeBackendsEnabled;
    const previous = alternativeBackendsEnabled;
    setAlternativeBackendsEnabled(next);
    try {
      setError(null);
      if (!next) {
        await resetAlternativeBackendSelections();
      }
      await setAppSetting("alternative_backends_enabled", next ? "true" : "false");
    } catch (e) {
      setAlternativeBackendsEnabled(previous);
      setError(String(e));
    }
  };

  const migrateCodexSelections = async (
    enableNative: boolean,
    backends: readonly AgentBackendConfig[],
  ) => {
    const [
      defaultBackendSetting,
      sessionModels,
      sessionProviders,
    ] = await Promise.all([
      getAppSetting("default_agent_backend"),
      listAppSettingsWithPrefix("model:"),
      listAppSettingsWithPrefix("model_provider:"),
    ]);
    const store = useAppStore.getState();
    const plan = planCodexBackendGateMigration({
      enableNative,
      defaultBackend: defaultBackendSetting,
      sessionProviders,
      selectedProviders: store.selectedModelProvider,
    });

    if (plan.resetDefault && plan.defaultBackend) {
      await setAppSetting("default_agent_backend", plan.defaultBackend);
      if (plan.toModel) {
        await setAppSetting("default_model", plan.toModel);
        setDefaultModel(plan.toModel);
      }
      setDefaultBackend(plan.defaultBackend);
      setDefaultAgentBackendId(plan.defaultBackend);
    }

    const persistedModels = new Map<string, string>();
    for (const [key, value] of sessionModels) {
      if (key.startsWith("model:")) {
        persistedModels.set(key.slice("model:".length), value);
      }
    }

    for (const sessionId of plan.sessionIds) {
      const model = resolveCodexBackendMigrationModel({
        plan,
        sessionId,
        persistedModels,
        selectedModels: store.selectedModel,
        backends,
      });
      if (model) {
        store.setSelectedModel(sessionId, model, plan.toBackend);
        await setAppSetting(`model:${sessionId}`, model);
      } else {
        store.setSelectedModelProvider(sessionId, plan.toBackend);
      }
      await setAppSetting(`model_provider:${sessionId}`, plan.toBackend);
      await resetAgentSession(sessionId);
      store.clearAgentQuestion(sessionId);
      store.clearPlanApproval(sessionId);
      store.clearAgentApproval(sessionId);
    }
  };

  const handleCodexToggle = async () => {
    if (!alternativeBackendsAvailable) return;
    const next = !codexEnabled;
    const previous = codexEnabled;
    let persistedToggle = false;
    setCodexEnabled(next);
    try {
      setError(null);
      await setAppSetting("codex_enabled", next ? "true" : "false");
      if (next) {
        await deleteAppSetting(autoDetectDisabledKey(NATIVE_CODEX_BACKEND));
      } else {
        await setAppSetting(autoDetectDisabledKey(NATIVE_CODEX_BACKEND), "true");
      }
      persistedToggle = true;
      const data = await listAgentBackends();
      setAgentBackends(data.backends);
      setDefaultBackend(data.default_backend_id);
      setDefaultAgentBackendId(data.default_backend_id);
      await migrateCodexSelections(next, data.backends);
    } catch (e) {
      setCodexEnabled(persistedToggle ? next : previous);
      setError(String(e));
    }
  };

  // Mirrors `handleCodexToggle`: turning the switch off by hand records
  // the auto-detect opt-out, so startup detection of `agy` won't turn it
  // back on; turning it on clears the opt-out.
  const handleAntigravityToggle = async () => {
    if (!alternativeBackendsAvailable) return;
    const next = !antigravityEnabled;
    const previous = antigravityEnabled;
    let persistedToggle = false;
    setAntigravityEnabled(next);
    try {
      setError(null);
      if (next) {
        await setAppSetting("antigravity_enabled", "true");
        await deleteAppSetting(autoDetectDisabledKey(ANTIGRAVITY_BACKEND));
      } else {
        // Opt-out first: if the second write fails, detection still can't
        // turn the switch back on behind the user's back.
        await setAppSetting(autoDetectDisabledKey(ANTIGRAVITY_BACKEND), "true");
        await setAppSetting("antigravity_enabled", "false");
      }
      persistedToggle = true;
      if (!next) await resetAntigravitySelections();
    } catch (e) {
      setAntigravityEnabled(persistedToggle ? next : previous);
      setError(String(e));
    }
  };

  // Filter effort levels based on selected default model
  const selectedDefaultModel = registry.find(
    (m) => (m.providerId ?? "anthropic") === defaultBackend && m.id === defaultModel,
  );
  const reasoningVariant = reasoningVariantForModel(selectedDefaultModel);
  const isCodex = reasoningVariant === "codex";
  const supportsEffort = selectedDefaultModel?.supportsEffort ?? isEffortSupported(defaultModel);
  const supportsFast = selectedDefaultModel?.supportsFastMode ?? isFastSupported(defaultModel);
  const availableEffortLevels = getReasoningLevels(defaultModel, reasoningVariant);
  const selectedEffort = normalizeReasoningLevel(
    defaultEffort,
    defaultModel,
    reasoningVariant,
  );
  const effortDisabled = !supportsEffort;
  const fastDisabled = !supportsFast;

  const showDefaults = part !== "providers";
  const showProviders = part !== "defaults";

  const resetToggle = (key: string, setter: (v: boolean) => void) => () => {
    setter(defaultBool(key));
    void saveSetting(key, defaultOf(key));
  };

  const effortLabel = isCodex
    ? t("models_default_codex_reasoning_effort")
    : t("models_default_effort");
  const showThinkingLabel = isCodex ? t("models_show_codex_reasoning") : t("models_show_thinking");

  return (
    <div>
      <h2 className={styles.sectionTitle}>
        {part === "defaults"
          ? t("new_chat_defaults_title")
          : part === "providers"
            ? t("nav_models_providers")
            : t("models_title")}
      </h2>
      {part === "providers" && (
        <p className={styles.sectionDescription}>
          {t("models_providers_defaults_note", { defaults: t("nav_new_chat_defaults") })}
        </p>
      )}

      {part === "defaults" && (
        <p className={styles.sectionDescription}>{t("new_chat_defaults_desc")}</p>
      )}
      {part === "providers" && (
        <p className={styles.sectionDescription}>{t("models_providers_desc")}</p>
      )}

      {error && <div className={styles.error}>{error}</div>}

      {showProviders && backendWarnings.length > 0 && (
        <div className={styles.backendWarningBanner} role="status" aria-live="polite">
          <div className={styles.backendWarningTitle}>
            {t("models_backend_warnings_title", "Some saved backend entries weren't loaded")}
          </div>
          <ul className={styles.backendWarningList}>
            {backendWarnings.map((msg, i) => (
              <li key={i}>{msg}</li>
            ))}
          </ul>
          <div className={styles.backendWarningHint}>
            {t(
              "models_backend_warnings_hint",
              "These entries are preserved in your settings and will reactivate on a build that supports them.",
            )}
          </div>
        </div>
      )}

      {showDefaults && (
        <>
          <SettingGroup title={part === "defaults" ? t("new_chat_defaults_section_agent") : undefined}>
            <SettingRow
              id="default-model"
              label={t("models_default_model")}
              description={t("models_default_model_desc")}
              modified={
                isKeyModified("default_model", defaultModel) ||
                isKeyModified("default_agent_backend", defaultBackend) ||
                isKeyModified("default_thinking", String(defaultThinking))
              }
              onReset={() => {
                void handleModelChange(
                  `${defaultOf("default_agent_backend")}/${defaultOf("default_model")}`,
                );
                if (defaultThinking) void handleThinkingChange(defaultOf("default_thinking"));
              }}
            >
              <div className={styles.inlineControl}>
                <div className={styles.defaultModelPickerWrapper}>
                  <SearchableSelect
                    options={registry.map((m) => ({
                      value: m.providerQualifiedId ?? `anthropic/${m.id}`,
                      label: m.providerLabel ? `${m.providerLabel} / ${m.label}` : m.label,
                    }))}
                    value={defaultModelValue}
                    onChange={handleModelChange}
                    ariaLabel={t("models_default_model")}
                  />
                </div>
                {reasoningVariant === "claude" && (
                  <select
                    className={`${styles.select} ${styles.selectWide}`}
                    value={defaultThinking ? "true" : "false"}
                    onChange={(e) => handleThinkingChange(e.target.value)}
                  >
                    <option value="false">{t("models_thinking_off")}</option>
                    <option value="true">{t("models_thinking_on")}</option>
                  </select>
                )}
              </div>
            </SettingRow>

            <SettingRow
              id="default-effort"
              label={effortLabel}
              labelText={effortLabel}
              description={
                <>
                  {isCodex
                    ? t("models_default_codex_reasoning_effort_desc")
                    : t("models_default_effort_desc")}
                  {effortDisabled && t("models_effort_not_supported")}
                </>
              }
              modified={isKeyModified("default_effort", defaultEffort)}
              onReset={() => void handleEffortChange(defaultOf("default_effort"))}
            >
              <select
                className={`${styles.select}${effortDisabled ? ` ${styles.selectDim}` : ""}`}
                value={selectedEffort}
                onChange={(e) => handleEffortChange(e.target.value)}
                disabled={effortDisabled}
              >
                {availableEffortLevels.map((l) => (
                  <option key={l.id} value={l.id}>
                    {l.label}
                  </option>
                ))}
              </select>
            </SettingRow>
          </SettingGroup>

          <SettingGroup title={part === "defaults" ? t("new_chat_defaults_section_behaviour") : undefined}>
            <SettingRow
              id="default-show-thinking"
              label={showThinkingLabel}
              description={
                isCodex ? t("models_show_codex_reasoning_desc") : t("models_show_thinking_desc")
              }
              modified={isKeyModified("default_show_thinking", String(defaultShowThinking))}
              onReset={resetToggle("default_show_thinking", setDefaultShowThinking)}
            >
              <SettingToggle
                checked={defaultShowThinking}
                label={showThinkingLabel}
                onChange={() =>
                  handleToggle(defaultShowThinking, setDefaultShowThinking, "default_show_thinking")()
                }
              />
            </SettingRow>

            <SettingRow
              id="default-plan-mode"
              label={t("models_default_plan_mode")}
              description={t("models_default_plan_mode_desc")}
              modified={isKeyModified("default_plan_mode", String(defaultPlanMode))}
              onReset={resetToggle("default_plan_mode", setDefaultPlanMode)}
            >
              <SettingToggle
                checked={defaultPlanMode}
                label={t("models_default_plan_mode")}
                onChange={() => handleToggle(defaultPlanMode, setDefaultPlanMode, "default_plan_mode")()}
              />
            </SettingRow>

            <SettingRow
              id="default-fast-mode"
              label={t("models_default_fast_mode")}
              description={
                <>
                  {t("models_default_fast_mode_desc")}
                  {fastDisabled && t("models_fast_not_supported")}
                </>
              }
              modified={isKeyModified("default_fast_mode", String(defaultFastMode))}
              onReset={resetToggle("default_fast_mode", setDefaultFastMode)}
            >
              <SettingToggle
                checked={defaultFastMode && !fastDisabled}
                label={t("models_default_fast_mode")}
                disabled={fastDisabled}
                onChange={() => handleToggle(defaultFastMode, setDefaultFastMode, "default_fast_mode")()}
              />
            </SettingRow>

            <SettingRow
              id="team-agent-session-tabs"
              label={t("models_team_agent_session_tabs")}
              description={t("models_team_agent_session_tabs_desc")}
              modified={isKeyModified("team_agent_session_tabs_enabled", String(teamAgentSessionTabs))}
              onReset={resetToggle("team_agent_session_tabs_enabled", setTeamAgentSessionTabs)}
            >
              <SettingToggle
                checked={teamAgentSessionTabs}
                label={t("models_team_agent_session_tabs")}
                onChange={() =>
                  handleToggle(
                    teamAgentSessionTabs,
                    setTeamAgentSessionTabs,
                    "team_agent_session_tabs_enabled",
                  )()
                }
              />
            </SettingRow>

            <SettingRow
              id="default-chrome"
              label={t("models_chrome")}
              description={t("models_chrome_desc")}
              modified={isKeyModified("default_chrome", String(defaultChrome))}
              onReset={resetToggle("default_chrome", setDefaultChrome)}
            >
              <SettingToggle
                checked={defaultChrome}
                label={t("models_chrome")}
                onChange={() => handleToggle(defaultChrome, setDefaultChrome, "default_chrome")()}
              />
            </SettingRow>
          </SettingGroup>
        </>
      )}

      {showProviders && (
        <SettingGroup>
          <SettingRow
            id="alternative-backends"
            label={t("models_alternative_backends")}
            description={t(
              alternativeBackendsAvailable
                ? "models_alternative_backends_desc"
                : "models_alternative_backends_unavailable_desc",
            )}
            modified={isKeyModified("alternative_backends_enabled", String(alternativeBackendsEnabled))}
            onReset={() => {
              if (alternativeBackendsEnabled) void handleAlternativeBackendsToggle();
            }}
          >
            <SettingToggle
              checked={alternativeBackendsEnabled}
              label={t("models_alternative_backends_aria")}
              disabled={!alternativeBackendsAvailable}
              onChange={() => void handleAlternativeBackendsToggle()}
            />
          </SettingRow>

          <SettingRow
            id="codex"
            label={t("models_codex")}
            description={t(
              alternativeBackendsAvailable ? "models_codex_desc" : "models_codex_unavailable_desc",
            )}
            modified={isKeyModified("codex_enabled", String(codexEnabled))}
            onReset={() => {
              if (codexEnabled) void handleCodexToggle();
            }}
          >
            <SettingToggle
              checked={codexEnabled}
              label={t("models_codex_aria")}
              disabled={!alternativeBackendsAvailable}
              onChange={() => void handleCodexToggle()}
            />
          </SettingRow>

          <SettingRow
            id="antigravity"
            label={t("models_antigravity")}
            description={t(
              alternativeBackendsAvailable
                ? "models_antigravity_desc"
                : "models_antigravity_unavailable_desc",
            )}
            modified={isKeyModified("antigravity_enabled", String(antigravityEnabled))}
            onReset={() => {
              if (antigravityEnabled) void handleAntigravityToggle();
            }}
          >
            <SettingToggle
              checked={antigravityEnabled}
              label={t("models_antigravity_aria")}
              disabled={!alternativeBackendsAvailable}
              onChange={() => void handleAntigravityToggle()}
            />
          </SettingRow>
        </SettingGroup>
      )}

      {part === "defaults" && (
        <p className={styles.sectionDescription}>
          {t("new_chat_defaults_moved_note", {
            providers: t("nav_models_providers"),
            pinned: t("nav_pinned_prompts_sentence"),
          })}
        </p>
      )}

      {showProviders && (anthropicBackend || visibleBackends.length > 0) && (
        <BackendSettingsPanel
          anthropicBackend={anthropicBackend}
          backends={visibleBackends}
          allowCustomAcp={alternativeBackendsAvailable && alternativeBackendsEnabled}
          namingModels={namingModels}
          onNamingModelChange={(backendId, model) => void handleNamingModelChange(backendId, model)}
          onBackends={setAgentBackends}
        />
      )}
    </div>
  );
}

function BackendSettingsPanel({
  anthropicBackend,
  backends,
  allowCustomAcp,
  namingModels,
  onNamingModelChange,
  onBackends,
}: {
  anthropicBackend: AgentBackendConfig | null;
  backends: AgentBackendConfig[];
  allowCustomAcp: boolean;
  namingModels: Record<string, string>;
  onNamingModelChange: (backendId: string, model: string) => void;
  onBackends: (backends: AgentBackendConfig[]) => void;
}) {
  const { t } = useTranslation("settings");
  return (
    <div>
      <div className={styles.settingRow}>
        <div className={styles.settingInfo}>
          <div className={styles.settingLabel}>{t("models_backends_title")}</div>
          <div className={styles.settingDescription}>
            {t("models_backends_desc")}
          </div>
        </div>
      </div>
      {anthropicBackend && (
        <ClaudeCodeAuthSetting
          anthropicBackend={anthropicBackend}
          namingModel={namingModels[anthropicBackend.id] ?? ""}
          onNamingModelChange={(model) => onNamingModelChange(anthropicBackend.id, model)}
        />
      )}
      {anthropicBackend && <ClaudeAccountsSetting />}
      {groupBackendCards(backends.filter((b) => b.id !== "anthropic")).map((item) =>
        item.kind === "endpoints" ? (
          // Every API endpoint lives in this one card, as tabs.
          <ApiEndpointsCard
            key="api-endpoints"
            endpoints={item.endpoints}
            existingIds={backends.map((b) => b.id)}
            canAdd={allowCustomAcp}
            onSaved={onBackends}
            renderEndpoint={(endpoint, heading) => (
              <BackendCard
                key={endpoint.id}
                backend={endpoint}
                heading={heading}
                namingModel={namingModels[endpoint.id] ?? ""}
                onNamingModelChange={(model) => onNamingModelChange(endpoint.id, model)}
                onSaved={onBackends}
              />
            )}
          />
        ) : (
          <BackendCard
            key={item.backend.id}
            backend={item.backend}
            namingModel={namingModels[item.backend.id] ?? ""}
            onNamingModelChange={(model) => onNamingModelChange(item.backend.id, model)}
            onSaved={onBackends}
          />
        ),
      )}
      {allowCustomAcp && (
        <AcpBackendAddForm
          existingIds={backends.map((b) => b.id)}
          onSaved={onBackends}
        />
      )}
    </div>
  );
}

function BackendCard({
  backend,
  heading,
  namingModel,
  onNamingModelChange,
  onSaved,
}: {
  backend: AgentBackendConfig;
  /** Drawn in place of the card's own title, for a card that shows one of
   *  several backends: the API endpoints card puts its tabs here, and the
   *  selected tab renames the endpoint this card is showing. */
  heading?: EndpointHeading;
  namingModel: string;
  onNamingModelChange: (model: string) => void;
  onSaved: (backends: AgentBackendConfig[]) => void;
}) {
  const { t } = useTranslation("settings");
  const [draft, setDraft] = useState(backend);
  const [secret, setSecret] = useState("");
  const [status, setStatus] = useState<string | null>(null);
  const [statusModelCount, setStatusModelCount] = useState<number | null>(null);
  const [cardError, setCardError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [saving, setSaving] = useState(false);
  const lastSavedDraftRef = useRef("");
  const draftSaveSeqRef = useRef(0);
  const secretSaveSeqRef = useRef(0);

  useEffect(() => {
    lastSavedDraftRef.current = JSON.stringify(backend);
    setDraft(backend);
    setSecret("");
    setStatus(null);
    setStatusModelCount(null);
    setCardError(null);
    setBusy(false);
    setSaving(false);
  }, [backend]);

  const discoveredModels = dedupeBackendModels(draft.discovered_models);
  const manualModels = dedupeBackendModels(draft.manual_models);
  // The OpenAI API card doubles as the OpenAI-compatible endpoint card. Its
  // catalog can be huge, so it gets a checklist (`BackendModelList`) instead
  // of the read-only chips, and its default is chosen among the checked rows.
  const curatesModels = supportsModelCuration(draft);
  const modelOptions = curatesModels
    ? backendModelRows(draft).filter((row) => row.selected)
    : dedupeBackendModels([...discoveredModels, ...manualModels]);
  const manualModelText = manualModels.map((m) => m.id).join(", ");
  const discoveryBackend = isDiscoveryBackend(draft);
  const usesCodexCliAuth = draft.kind === "codex_subscription" || draft.kind === "codex_native";
  const usesAntigravityCliAuth = draft.kind === "antigravity";
  const usesCustomAcp = draft.kind === "custom_acp";
  const usesGrokCliAuth = draft.kind === "grok";
  const usesCliAuth = usesCodexCliAuth || usesAntigravityCliAuth || usesGrokCliAuth || usesCustomAcp;
  const showBaseUrl = !usesCliAuth;
  const showSecret = !usesCliAuth;
  const showManualModels =
    draft.kind === "custom_anthropic" ||
    draft.kind === "custom_openai" ||
    draft.kind === "custom_acp";
  const showTestButton = shouldShowBackendTestButton(draft);
  const actualModelCount = countBackendModels(draft);
  const displayModelCount = actualModelCount > 0 ? actualModelCount : statusModelCount ?? 0;
  const selectedDefaultModel = modelOptions.some((model) => model.id === draft.default_model)
    ? draft.default_model ?? ""
    : "";

  const applySavedBackends = (saved: AgentBackendConfig[]) => {
    onSaved(saved);
    const refreshed = saved.find((item) => item.id === draft.id);
    if (refreshed) {
      setDraft(refreshed);
    }
    return refreshed;
  };

  const persistDraft = useCallback(async (nextDraft: AgentBackendConfig) => {
    const saved = await saveAgentBackend(nextDraft);
    onSaved(saved);
    const refreshed = saved.find((item) => item.id === nextDraft.id);
    lastSavedDraftRef.current = JSON.stringify(refreshed ?? nextDraft);
    return saved;
  }, [onSaved]);

  useEffect(() => {
    const serialized = JSON.stringify(draft);
    if (serialized === lastSavedDraftRef.current) return;
    const seq = draftSaveSeqRef.current + 1;
    draftSaveSeqRef.current = seq;
    setSaving(true);
    const handle = window.setTimeout(() => {
      void persistDraft(draft)
        .then(() => {
          if (draftSaveSeqRef.current !== seq) return;
          setStatusModelCount(null);
          setStatus(t("models_backend_status_saved"));
          setCardError(null);
        })
        .catch((e) => {
          if (draftSaveSeqRef.current !== seq) return;
          setCardError(formatBackendError(e, draft));
        })
        .finally(() => {
          if (draftSaveSeqRef.current === seq) setSaving(false);
        });
    }, 450);
    return () => window.clearTimeout(handle);
  }, [draft, persistDraft, t]);

  useEffect(() => {
    if (!secret) return;
    const seq = secretSaveSeqRef.current + 1;
    secretSaveSeqRef.current = seq;
    setSaving(true);
    const handle = window.setTimeout(() => {
      void saveAgentBackendSecret({ backend_id: draft.id, value: secret })
        .then(() => {
          if (secretSaveSeqRef.current !== seq) return;
          setSecret("");
          setStatus(t("models_backend_status_saved"));
          setCardError(null);
        })
        .catch((e) => {
          if (secretSaveSeqRef.current !== seq) return;
          setCardError(formatBackendError(e, draft));
        })
        .finally(() => {
          if (secretSaveSeqRef.current === seq) setSaving(false);
        });
    }, 650);
    return () => window.clearTimeout(handle);
  }, [draft, secret, t]);

  const persistCurrentDraft = async () => {
    if (secret) {
      await saveAgentBackendSecret({ backend_id: draft.id, value: secret });
      setSecret("");
    }
    return persistDraft(draft);
  };

  const refresh = async () => {
    try {
      setCardError(null);
      setBusy(true);
      await persistCurrentDraft();
      const saved = await refreshAgentBackendModels(draft.id);
      const refreshed = applySavedBackends(saved);
      const count = (refreshed?.discovered_models.length ?? 0) + (refreshed?.manual_models.length ?? 0);
      setStatusModelCount(count);
      setStatus(t("models_backend_status_refreshed", { count }));
    } catch (e) {
      setCardError(formatBackendError(e, draft));
    } finally {
      setBusy(false);
    }
  };

  const test = async () => {
    try {
      setCardError(null);
      setBusy(true);
      await persistCurrentDraft();
      const result = await testAgentBackend(draft.id);
      let refreshed: AgentBackendConfig | undefined;
      if (result.backends) {
        refreshed = applySavedBackends(result.backends);
      } else if (result.ok && discoveryBackend) {
        const saved = await refreshAgentBackendModels(draft.id);
        refreshed = applySavedBackends(saved);
      }
      const count = refreshed ? countBackendModels(refreshed) : parseModelCount(result.message);
      setStatusModelCount(count);
      if (result.ok) {
        setStatus(result.message);
      } else {
        // A failed test (for example a key the endpoint refused) is an
        // error to act on, not a passing status line.
        setStatus(null);
        setCardError(result.message);
      }
    } catch (e) {
      setCardError(formatBackendError(e, draft));
    } finally {
      setBusy(false);
    }
  };

  const updateModels = (value: string) => {
    setDraft({
      ...draft,
      manual_models: value
        .split(",")
        .map((m) => m.trim())
        .filter(Boolean)
        .map((id) => ({
          id,
          label: id,
          context_window_tokens: draft.context_window_default,
          discovered: false,
        })),
    });
  };

  // An endpoint other than OpenAI's own may speak either protocol, so the
  // card says which one it found and lets the user force one.
  const endpointCard = draft.kind === "openai_api";
  // The Protocol field is always on the card so the form does not reflow
  // while a Base URL is typed. It is locked only once the URL names
  // OpenAI's own API, which speaks OpenAI Responses and nothing else; with
  // no URL yet, the protocol can be picked first.
  const protocolIsChoice = protocolIsSelectable(draft);
  const detectedProtocol = showsApiProtocol(draft)
    ? detectedApiProtocol(draft)
    : protocolIsChoice
      ? null
      : "openai_responses";
  const protocolLabel = (protocol: "anthropic_messages" | "openai_responses") =>
    t(
      protocol === "anthropic_messages"
        ? "models_backend_protocol_anthropic"
        : "models_backend_protocol_openai",
    );
  const effectiveProtocol = !endpointCard
    ? null
    : protocolIsChoice
      ? (draft.api_protocol ?? detectedProtocol)
      : detectedProtocol;
  const protocolField = endpointCard && (
    <label className={styles.backendField}>
      <span className={styles.backendFieldLabel}>{t("models_backend_protocol")}</span>
      <select
        className={styles.select}
        // A choice left over from another Base URL does not apply to
        // OpenAI's own API, so it is not shown as if it did.
        value={protocolIsChoice ? apiProtocolValue(draft) : ""}
        disabled={!protocolIsChoice}
        title={protocolIsChoice ? undefined : t("models_backend_protocol_openai_only")}
        onChange={(e) =>
          setDraft({ ...draft, api_protocol: apiProtocolFromValue(e.target.value) })
        }
      >
        <option value="">
          {detectedProtocol
            ? t("models_backend_protocol_auto_detected", {
                protocol: protocolLabel(detectedProtocol),
              })
            : t("models_backend_protocol_auto")}
        </option>
        <option value="anthropic_messages">{protocolLabel("anthropic_messages")}</option>
        <option value="openai_responses">{protocolLabel("openai_responses")}</option>
      </select>
    </label>
  );

  const secretField = showSecret && (
    <label className={styles.backendField}>
      <span className={styles.backendFieldLabel}>{t("models_backend_secret")}</span>
      <input
        className={styles.input}
        type="password"
        value={secret}
        placeholder={draft.has_secret ? t("models_backend_secret_saved") : t("models_backend_secret")}
        onChange={(e) => setSecret(e.target.value)}
      />
    </label>
  );

  return (
    <div className={styles.settingRow}>
      <div className={styles.settingInfo}>
        {/* This card reaches whatever endpoint its Base URL names, OpenAI's
            or not, so it is headed by what it is. The endpoint's own name
            ("OpenAI API", or one taken from the host) sits in the summary
            line, renamable in place, and heads its models in the chat
            model picker. */}
        {heading ? (
          heading({
            label: draft.label,
            onRename: (label) => setDraft({ ...draft, label }),
          })
        ) : (
          <div className={styles.settingLabel}>
            {endpointCard ? t("models_backend_api_endpoints") : draft.label}
          </div>
        )}
        <div className={styles.settingDescription}>
          {/* An API endpoint's name is its tab, so the line starts with the
              protocol. Shown without tabs, the name leads the line instead. */}
          {!endpointCard ? (
            `${draft.kind} · `
          ) : (
            <>
              {!heading && (
                <>
                  <EditableBackendName
                    label={draft.label}
                    fallback={DEFAULT_OPENAI_API_LABEL}
                    onCommit={(label) => setDraft({ ...draft, label })}
                  />
                  {" · "}
                </>
              )}
              {effectiveProtocol ? `${protocolLabel(effectiveProtocol)} · ` : ""}
            </>
          )}
          {displayModelCount} models
          {saving ? ` · ${t("models_backend_status_saving")}` : ""}
          {status ? ` · ${status}` : ""}
        </div>
        {usesGrokCliAuth && (
          <div className={styles.settingDescription}>{t("models_backend_grok_setup")}</div>
        )}
        {cardError && (
          <div className={styles.backendError} role="alert">
            {cardError}
          </div>
        )}
        <div
          className={
            endpointCard
              ? `${styles.backendForm} ${styles.backendFormPairs}`
              : styles.backendForm
          }
        >
          {showBaseUrl && (
            <label className={styles.backendField}>
              <span className={styles.backendFieldLabel}>{t("models_backend_base_url")}</span>
              <input
                className={styles.input}
                value={draft.base_url ?? ""}
                // Left empty, this card talks to OpenAI's own API; say so
                // rather than leaving the default invisible.
                placeholder={endpointCard ? OPENAI_API_BASE_URL : t("models_backend_base_url")}
                onChange={(e) => setDraft({ ...draft, base_url: e.target.value || null })}
              />
            </label>
          )}
          {usesCustomAcp && (
            <>
              <label className={styles.backendField}>
                <span className={styles.backendFieldLabel}>{t("models_acp_command_label")}</span>
                <input
                  className={styles.input}
                  value={draft.command ?? ""}
                  placeholder={t("models_acp_command_placeholder")}
                  onChange={(e) => setDraft({ ...draft, command: e.target.value || null })}
                />
              </label>
              <label className={styles.backendField}>
                <span className={styles.backendFieldLabel}>{t("models_acp_args_label")}</span>
                <input
                  className={styles.input}
                  value={(draft.args ?? []).join(" ")}
                  placeholder={t("models_acp_args_placeholder")}
                  onChange={(e) => setDraft({ ...draft, args: parseAcpArgs(e.target.value) })}
                />
              </label>
            </>
          )}
          {curatesModels && secretField}
          {protocolField}
          {discoveryBackend || modelOptions.length > 0 ? (
            // `SearchableSelect` renders a `<button>` trigger and a
            // popover containing more buttons. Nesting interactive
            // controls inside a `<label>` produces ambiguous click /
            // focus behavior for keyboard and assistive-tech users, so
            // pair the field with a labeled `<div>` and let
            // `SearchableSelect`'s `aria-labelledby` carry the name.
            <div className={styles.backendField}>
              <span
                id={`${draft.id}-default-model-label`}
                className={styles.backendFieldLabel}
              >
                {t("models_backend_default_model")}
              </span>
              <SearchableSelect
                options={modelOptions.map((model) => ({
                  value: model.id,
                  label: model.label || model.id,
                }))}
                value={selectedDefaultModel}
                onChange={(next) =>
                  setDraft({ ...draft, default_model: next || null })
                }
                autoOption={{ value: "", label: t("models_backend_default_auto") }}
                ariaLabelledBy={`${draft.id}-default-model-label`}
              />
            </div>
          ) : (
            <label className={styles.backendField}>
              <span className={styles.backendFieldLabel}>{t("models_backend_default_model")}</span>
              <input
                className={styles.input}
                value={draft.default_model ?? ""}
                placeholder={t("models_backend_default_model")}
                onChange={(e) => setDraft({ ...draft, default_model: e.target.value || null })}
              />
            </label>
          )}
          <WorkspaceNamingModelField
            backend={draft}
            value={namingModel}
            onChange={onNamingModelChange}
            isDiscoveryBackend={discoveryBackend}
          />
        </div>
        {curatesModels && (
          <BackendModelList
            backend={draft}
            onChange={(patch) => setDraft({ ...draft, ...patch })}
          />
        )}
        {!curatesModels && (
        <div className={styles.backendForm}>
          {discoveryBackend && (
            // Expandable `<button>` headers don't belong inside a
            // `<label>`; use a `<div>` + labeled span connected via aria.
            <div
              className={styles.backendField}
              role="group"
              aria-labelledby={`${draft.id}-discovered-models-label`}
            >
              <span
                id={`${draft.id}-discovered-models-label`}
                className={styles.backendFieldLabel}
              >
                {t("models_backend_discovered_models")}
              </span>
              <div className={styles.modelChipList}>
                {discoveredModels.length > 0 ? (
                  discoveredModels.map((model) => (
                    <span key={model.id} className={styles.modelChip}>{model.label || model.id}</span>
                  ))
                ) : (
                  <span className={styles.modelChipEmpty}>{t("models_backend_no_discovered_models")}</span>
                )}
              </div>
            </div>
          )}
          {showManualModels && (
            <label className={styles.backendField}>
              <span className={styles.backendFieldLabel}>{t("models_backend_manual_models")}</span>
              <input
                className={styles.input}
                value={manualModelText}
                placeholder={t("models_backend_manual_models_placeholder")}
                onChange={(e) => updateModels(e.target.value)}
              />
            </label>
          )}
          {secretField}
        </div>
        )}
      </div>
      <div className={styles.settingControl}>
        <div className={styles.backendActions}>
          <button
            className={styles.toggle}
            role="switch"
            aria-checked={draft.enabled}
            aria-label={t("models_backend_enabled")}
            data-checked={draft.enabled}
            onClick={() => setDraft({ ...draft, enabled: !draft.enabled })}
          >
            <div className={styles.toggleKnob} />
          </button>
          {showTestButton && (
            <button className={styles.iconBtn} onClick={test} disabled={busy}>{t("models_backend_test")}</button>
          )}
          {discoveryBackend && (
            <button className={styles.iconBtn} onClick={refresh} disabled={busy}>{t("models_backend_refresh")}</button>
          )}
          {usesCodexCliAuth && (
            <button className={styles.iconBtn} onClick={() => void launchCodexLogin()} disabled={busy}>
              {t("models_backend_login")}
            </button>
          )}
          {usesAntigravityCliAuth && (
            <button
              className={styles.iconBtn}
              onClick={() => void launchAntigravityLogin()}
              disabled={busy}
            >
              {t("models_backend_antigravity_login")}
            </button>
          )}
          {(usesCustomAcp || isAddedApiEndpoint(draft)) && (
            <button
              className={styles.iconBtn}
              disabled={busy}
              onClick={() => {
                setBusy(true);
                void deleteAgentBackend(draft.id)
                  .then((remaining) => onSaved(remaining))
                  .catch((e) => setCardError(formatBackendError(e, draft)))
                  .finally(() => setBusy(false));
              }}
            >
              {t("models_acp_remove")}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

function dedupeBackendModels(models: AgentBackendConfig["manual_models"]) {
  const seen = new Set<string>();
  return models.filter((model) => {
    if (!model.id || seen.has(model.id)) return false;
    seen.add(model.id);
    return true;
  });
}

function countBackendModels(backend: AgentBackendConfig) {
  return dedupeBackendModels([...backend.discovered_models, ...backend.manual_models]).length;
}

function parseModelCount(message: string) {
  const match = message.match(/Found\s+(\d+)\s+model/i);
  return match ? Number(match[1]) : null;
}

function isDiscoveryBackend(backend: AgentBackendConfig) {
  return (
    backend.model_discovery ||
    backend.kind === "ollama" ||
    backend.kind === "openai_api" ||
    backend.kind === "codex_native" ||
    backend.kind === "antigravity" ||
    backend.kind === "grok" ||
    backend.kind === "custom_acp"
  );
}
