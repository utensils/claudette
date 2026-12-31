import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { getAppSetting } from "../../../services/tauri";
import { tooltipAttributes } from "../../../hotkeys/display";
import { isMacHotkeyPlatform } from "../../../hotkeys/platform";
import { ModelSelector, is1mContextModel, get1mFallback } from "../ModelSelector";
import { findModelInRegistry, type Model } from "../modelRegistry";
import { useModelRegistry } from "../useModelRegistry";
import { useModelAccess } from "../useModelAccess";
import { modelAccessBadge, shortAccessBadge } from "../modelAccess";
import { isFastSupported, isEffortSupported } from "../modelCapabilities";
import {
  normalizeReasoningLevel,
  reasoningVariantForModel,
} from "../reasoningControls";
import { applySelectedModel } from "../applySelectedModel";
import { applyPlanModeMountDefault, setPlanModeAndPersist } from "../planModePersistence";
import { ReviewLevelPill } from "../../factory/recipe/ReviewLevelPill";
import { ToolbarPill } from "./ToolbarPill";
import { resolveNewChatDefaultModel } from "../newChatMenuModel";
import { ReasoningPill } from "./ReasoningPill";
import { OverflowMenu } from "./OverflowMenu";
import { ClaudeFlagsTooltip } from "./ClaudeFlagsTooltip";
import { ClaudeAccountPill } from "./ClaudeAccountPill";
import styles from "./ComposerToolbar.module.css";

const UNPREFIXED_COMPOSER_PROVIDER_KINDS: ReadonlySet<string> = new Set([
  "anthropic",
  "codex_native",
  "antigravity",
]);

const UNPREFIXED_COMPOSER_PROVIDER_IDS: ReadonlySet<string> = new Set([
  "anthropic",
  "codex",
  "codex-native",
  "experimental-codex",
  "antigravity",
]);

/**
 * Label shown on the composer toolbar's model pill. First-party providers
 * (Claude Code, Codex, Antigravity) render their model name alone; third-party
 * and custom backends keep their `<provider> / <model>` prefix so endpoints
 * exposing overlapping model names stay distinguishable.
 */
export function formatComposerModelLabel(
  model:
    | Pick<Model, "label" | "providerId" | "providerKind" | "providerLabel">
    | undefined,
  fallbackModelId: string,
): string {
  if (!model) return fallbackModelId;
  const omitProviderPrefix =
    !model.providerLabel ||
    (model.providerKind !== undefined &&
      UNPREFIXED_COMPOSER_PROVIDER_KINDS.has(model.providerKind)) ||
    (model.providerId !== undefined &&
      UNPREFIXED_COMPOSER_PROVIDER_IDS.has(model.providerId));
  return omitProviderPrefix
    ? model.label
    : `${model.providerLabel} / ${model.label}`;
}

interface ComposerToolbarProps {
  sessionId: string;
  workspaceId: string;
  repoId: string | null;
  /** Blocks controls that mutate turn configuration. Env preparation must not set this. */
  configDisabled: boolean;
  /** Blocks actions that require a ready workspace environment. */
  sendDisabled: boolean;
  /** True while a turn is in flight. Pills that mutate session state stay locked;
   *  the overflow menu's Remote Control row uses this to queue mid-turn enables. */
  isRunning: boolean;
  isRemote: boolean;
}

export function ComposerToolbar({
  sessionId,
  workspaceId,
  repoId,
  configDisabled,
  sendDisabled,
  isRunning,
  isRemote,
}: ComposerToolbarProps) {
  const { t } = useTranslation("chat");
  // Session-mutating pills (model, plan, reasoning) keep their pre-split
  // behavior: locked whenever a turn is running.
  // Env preparation only blocks actions that need the resolved environment;
  // users can still configure the first turn while that warmup runs.
  // The overflow menu deliberately opts out so users can queue Remote
  // Control mid-turn — see `OverflowMenu` for the per-item gating.
  const mutationDisabled = configDisabled || isRunning;
  const selectedModel = useAppStore((s) => s.selectedModel[sessionId] ?? "opus");
  const selectedProvider = useAppStore((s) => s.selectedModelProvider[sessionId] ?? "anthropic");
  const disable1mContext = useAppStore((s) => s.disable1mContext);
  const planMode = useAppStore((s) => s.planMode[sessionId] ?? false);
  const modelSelectorOpen = useAppStore((s) => s.modelSelectorOpen);
  const modelAccess = useModelAccess(workspaceId, repoId, modelSelectorOpen);
  const keybindings = useAppStore((s) => s.keybindings);
  const setSelectedModel = useAppStore((s) => s.setSelectedModel);
  const setFastMode = useAppStore((s) => s.setFastMode);
  const setThinkingEnabled = useAppStore((s) => s.setThinkingEnabled);
  const setEffortLevel = useAppStore((s) => s.setEffortLevel);
  const setChromeEnabled = useAppStore((s) => s.setChromeEnabled);
  const setShowThinkingBlocks = useAppStore((s) => s.setShowThinkingBlocks);
  const setModelSelectorOpen = useAppStore((s) => s.setModelSelectorOpen);
  const claudeFlagsState = useAppStore(
    (s) => s.claudeFlagsByWorkspace[workspaceId],
  );
  const loadWorkspaceClaudeFlags = useAppStore(
    (s) => s.loadWorkspaceClaudeFlags,
  );

  useEffect(() => {
    if (!claudeFlagsState) {
      void loadWorkspaceClaudeFlags(workspaceId, repoId);
    }
  }, [workspaceId, repoId, claudeFlagsState, loadWorkspaceClaudeFlags]);

  const resolvedFlags = claudeFlagsState?.resolved ?? [];

  const [loaded, setLoaded] = useState(false);
  // Single source for visibility (feature flags + OAuth gate) — see
  // `useModelRegistry`.
  const registry = useModelRegistry();
  const registryRef = useRef(registry);
  useEffect(() => {
    registryRef.current = registry;
  }, [registry]);

  useEffect(() => {
    let cancelled = false;
    async function load() {
      const [model, provider, fast, thinking, plan, effort, showThinking, chrome, defModel, defProvider, defFast, defThinking, defPlan, defEffort, defShowThinking, defChrome] = await Promise.all([
        getAppSetting(`model:${sessionId}`),
        getAppSetting(`model_provider:${sessionId}`),
        getAppSetting(`fast_mode:${sessionId}`),
        getAppSetting(`thinking_enabled:${sessionId}`),
        getAppSetting(`plan_mode:${sessionId}`),
        getAppSetting(`effort_level:${sessionId}`),
        getAppSetting(`show_thinking:${sessionId}`),
        getAppSetting(`chrome_enabled:${sessionId}`),
        getAppSetting("default_model"),
        getAppSetting("default_agent_backend"),
        getAppSetting("default_fast_mode"),
        getAppSetting("default_thinking"),
        getAppSetting("default_plan_mode"),
        getAppSetting("default_effort"),
        getAppSetting("default_show_thinking"),
        getAppSetting("default_chrome"),
      ]);
      if (cancelled) return;
      // Shared with the "+" menu's default row so its label matches.
      const newChatDefault = resolveNewChatDefaultModel(defModel, defProvider);
      const loadedModel = model ?? newChatDefault.model;
      const loadedProvider = provider ?? newChatDefault.provider;
      const loadedEntry = findModelInRegistry(registryRef.current, loadedModel, loadedProvider);
      const supportsFast = loadedEntry?.supportsFastMode ?? isFastSupported(loadedModel);
      const supportsEffort = loadedEntry?.supportsEffort ?? isEffortSupported(loadedModel);
      setSelectedModel(sessionId, loadedModel, loadedProvider);
      const effectiveFast = supportsFast && (fast === "true" || (!fast && defFast === "true"));
      const effectiveThinking = thinking === "true" || (!thinking && defThinking === "true");
      setFastMode(sessionId, effectiveFast);
      setThinkingEnabled(sessionId, effectiveThinking);
      applyPlanModeMountDefault(sessionId, plan, defPlan === "true");
      const effectiveEffort = effort ?? defEffort;
      if (effectiveEffort) {
        const normalized = !supportsEffort
          ? "auto"
          : normalizeReasoningLevel(
              effectiveEffort,
              loadedModel,
              reasoningVariantForModel(loadedEntry),
            );
        setEffortLevel(sessionId, normalized);
      }
      setShowThinkingBlocks(sessionId, showThinking === "true" || (!showThinking && defShowThinking === "true"));
      setChromeEnabled(sessionId, chrome === "true" || (!chrome && defChrome === "true"));
      setLoaded(true);
    }
    load();
    return () => { cancelled = true; };
  }, [sessionId, setSelectedModel, setFastMode, setThinkingEnabled, setEffortLevel, setShowThinkingBlocks, setChromeEnabled]);

  const handleModelSelect = useCallback(
    async (model: string, providerId = "anthropic") => {
      if (model !== selectedModel || providerId !== selectedProvider) {
        await applySelectedModel(sessionId, model, providerId);
      }
      setModelSelectorOpen(false);
    },
    [sessionId, selectedModel, selectedProvider, setModelSelectorOpen],
  );

  const togglePlan = useCallback(async () => {
    await setPlanModeAndPersist(sessionId, !planMode);
  }, [sessionId, planMode]);

  // The Cmd/Ctrl+T thinking-mode hotkey lived here as a raw
  // `window.addEventListener("keydown")` listener. It's been removed —
  // Cmd+T is now the registered `global.new-tab` action (see
  // `useKeyboardShortcuts`), and thinking remains toggleable via the
  // ReasoningPill click + the command palette ("Toggle thinking").

  useEffect(() => {
    if (!loaded || !disable1mContext) return;
    if (is1mContextModel(selectedModel)) {
      void applySelectedModel(sessionId, get1mFallback(selectedModel));
    }
  }, [loaded, disable1mContext, selectedModel, sessionId]);

  const currentModel = registry.find(
    (m) => m.id === selectedModel && (m.providerId ?? "anthropic") === selectedProvider,
  );
  const modelLabel = formatComposerModelLabel(currentModel, selectedModel);
  const accessBadge =
    selectedProvider === "anthropic" ? modelAccessBadge(selectedModel, modelAccess) : null;
  const changeModelTitle = accessBadge
    ? t("change_model_access", { badge: accessBadge })
    : t("change_model");
  const isExtraUsage = currentModel?.extraUsage ?? false;
  const isMac = isMacHotkeyPlatform();

  if (!loaded) return null;

  return (
    <div className={styles.toolbar}>
      <div className={styles.modelPillWrap}>
        <ToolbarPill
          icon={<Icon name="generate" size={14} />}
          label={modelLabel}
          chevron
          onClick={() => setModelSelectorOpen(!modelSelectorOpen)}
          ariaExpanded={modelSelectorOpen}
          disabled={mutationDisabled}
          title={isExtraUsage ? t("change_model_extra_usage") : changeModelTitle}
        >
          {accessBadge && (
            <span className={styles.accessBadge}>{shortAccessBadge(accessBadge)}</span>
          )}
          {isExtraUsage && <Icon name="cost" size={14} className={styles.extraUsage} />}
        </ToolbarPill>
        {modelSelectorOpen && (
          <ModelSelector
            selected={selectedModel}
            selectedProvider={selectedProvider}
            modelAccess={modelAccess}
            onSelect={handleModelSelect}
            onClose={() => setModelSelectorOpen(false)}
          />
        )}
      </div>

      <ClaudeAccountPill
        sessionId={sessionId}
        workspaceId={workspaceId}
        repoId={repoId}
        disabled={mutationDisabled}
      />

      <ToolbarPill
        icon={<Icon name="docs" size={14} />}
        label={t("plan_chip")}
        active={planMode}
        onClick={togglePlan}
        disabled={mutationDisabled}
        {...tooltipAttributes(
          planMode ? t("plan_mode_disable") : t("plan_mode_enable"),
          "global.toggle-plan-mode",
          keybindings,
          isMac,
        )}
        ariaPressed={planMode}
      />

      <ReasoningPill sessionId={sessionId} disabled={mutationDisabled} />

      <ReviewLevelPill sessionId={sessionId} />

      <ClaudeFlagsTooltip resolved={resolvedFlags} />

      <OverflowMenu
        sessionId={sessionId}
        configDisabled={configDisabled}
        sendDisabled={sendDisabled}
        isRunning={isRunning}
        isRemote={isRemote}
      />
    </div>
  );
}
