import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { usePendingStop } from "../../hooks/usePendingStop";
import { getAppSetting, setAppSetting } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import chatStyles from "../chat/ChatPanel.module.css";
import sendStyles from "../chat/composer/ComposerSendControls.module.css";
import { formatComposerModelLabel } from "../chat/composer/ComposerToolbar";
import toolbarStyles from "../chat/composer/ComposerToolbar.module.css";
import { ReasoningPill } from "../chat/composer/ReasoningPill";
import { ToolbarPill } from "../chat/composer/ToolbarPill";
import { isEffortSupported } from "../chat/modelCapabilities";
import {
  findModelInRegistry,
  get1mFallback,
  is1mContextModel,
} from "../chat/modelRegistry";
import { ModelSelector } from "../chat/ModelSelector";
import { resolveNewChatDefaultModel } from "../chat/newChatMenuModel";
import {
  normalizeReasoningLevel,
  reasoningVariantForModel,
} from "../chat/reasoningControls";
import { useModelRegistry } from "../chat/useModelRegistry";
import { Button, Icon, LoadingLabel } from "../ui";
import { APP_CHAT_SESSION_ID } from "./appChatAdapter";
import styles from "./ClaudetteChat.module.css";

interface AppChatComposerProps {
  running: boolean;
  autoFocus: boolean;
  onSend: () => void;
  onStop: () => void | Promise<void>;
}

function fitDraft(input: HTMLTextAreaElement) {
  input.style.height = "auto";
  input.style.height = `${input.scrollHeight}px`;
}

/**
 * Claudette Chat composer built from the same `ChatPanel.module.css` input
 * shell, `ModelSelector`, `ReasoningPill`, and send/stop controls used in
 * workspace chats, while sharing one in-memory draft across view/drawer modes.
 */
export function AppChatComposer({
  running,
  autoFocus,
  onSend,
  onStop,
}: AppChatComposerProps) {
  const { t } = useTranslation("appChat");
  const { t: tChat } = useTranslation("chat");
  const draft = useAppStore((s) => s.appChatDraft);
  const setDraft = useAppStore((s) => s.setAppChatDraft);
  const sending = useAppStore((s) => s.appChatSending);
  const [modelOpen, setModelOpen] = useState(false);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const hintId = useId();

  const selectedModel = useAppStore(
    (s) => s.selectedModel[APP_CHAT_SESSION_ID] ?? "opus",
  );
  const selectedProvider = useAppStore(
    (s) => s.selectedModelProvider[APP_CHAT_SESSION_ID] ?? "anthropic",
  );
  const disable1mContext = useAppStore((s) => s.disable1mContext);
  const setSelectedModel = useAppStore((s) => s.setSelectedModel);
  const setThinkingEnabled = useAppStore((s) => s.setThinkingEnabled);
  const setEffortLevel = useAppStore((s) => s.setEffortLevel);
  const setShowThinkingBlocks = useAppStore((s) => s.setShowThinkingBlocks);

  const registry = useModelRegistry();
  const registryRef = useRef(registry);
  useEffect(() => {
    registryRef.current = registry;
  }, [registry]);

  // Hydrate initial model/reasoning settings for Claudette Chat from saved
  // preferences (falling back to global defaults) without overwriting state
  // already populated in the store.
  useEffect(() => {
    let cancelled = false;
    const safeGet = (key: string) => getAppSetting(key).catch(() => null);
    void Promise.all([
      safeGet(`model:${APP_CHAT_SESSION_ID}`),
      safeGet(`model_provider:${APP_CHAT_SESSION_ID}`),
      safeGet(`thinking_enabled:${APP_CHAT_SESSION_ID}`),
      safeGet(`effort_level:${APP_CHAT_SESSION_ID}`),
      safeGet(`show_thinking:${APP_CHAT_SESSION_ID}`),
      safeGet("default_model"),
      safeGet("default_agent_backend"),
      safeGet("default_thinking"),
      safeGet("default_effort"),
      safeGet("default_show_thinking"),
    ]).then(
      ([
        model,
        provider,
        thinking,
        effort,
        showThinking,
        defModel,
        defProvider,
        defThinking,
        defEffort,
        defShowThinking,
      ]) => {
        if (cancelled) return;
        const store = useAppStore.getState();
        const defaults = resolveNewChatDefaultModel(defModel, defProvider);
        const loadedModel = model ?? defaults.model;
        const loadedProvider = provider ?? defaults.provider;
        const entry = findModelInRegistry(
          registryRef.current,
          loadedModel,
          loadedProvider,
        );
        const supportsEffort =
          entry?.supportsEffort ?? isEffortSupported(loadedModel);

        if (!(APP_CHAT_SESSION_ID in store.selectedModel)) {
          setSelectedModel(APP_CHAT_SESSION_ID, loadedModel, loadedProvider);
        }
        if (!(APP_CHAT_SESSION_ID in store.thinkingEnabled)) {
          setThinkingEnabled(
            APP_CHAT_SESSION_ID,
            thinking === "true" || (!thinking && defThinking === "true"),
          );
        }
        if (!(APP_CHAT_SESSION_ID in store.showThinkingBlocks)) {
          setShowThinkingBlocks(
            APP_CHAT_SESSION_ID,
            showThinking === "true" ||
              (!showThinking && defShowThinking === "true"),
          );
        }
        const effectiveEffort = effort ?? defEffort;
        if (!(APP_CHAT_SESSION_ID in store.effortLevel) && effectiveEffort) {
          const normalized = !supportsEffort
            ? "auto"
            : normalizeReasoningLevel(
                effectiveEffort,
                loadedModel,
                reasoningVariantForModel(entry),
              );
          setEffortLevel(APP_CHAT_SESSION_ID, normalized);
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, [
    setEffortLevel,
    setSelectedModel,
    setShowThinkingBlocks,
    setThinkingEnabled,
  ]);

  useLayoutEffect(() => {
    if (inputRef.current) fitDraft(inputRef.current);
  }, [draft]);

  // Reflow wrapped lines on panel resize, ignoring our own height changes.
  useLayoutEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    let width = input.clientWidth;
    let frame = 0;
    const observer = new ResizeObserver(() => {
      if (width === input.clientWidth) return;
      width = input.clientWidth;
      // Changing the observed box during delivery causes a resize loop warning.
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => fitDraft(input));
    });
    observer.observe(input);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, []);

  const handleModelSelect = useCallback(
    async (rawModel: string, providerId = "anthropic") => {
      const model =
        disable1mContext && is1mContextModel(rawModel)
          ? get1mFallback(rawModel)
          : rawModel;
      setSelectedModel(APP_CHAT_SESSION_ID, model, providerId);
      setModelOpen(false);
      void setAppSetting(`model:${APP_CHAT_SESSION_ID}`, model).catch(() => {});
      void setAppSetting(
        `model_provider:${APP_CHAT_SESSION_ID}`,
        providerId,
      ).catch(() => {});

      const entry = findModelInRegistry(registryRef.current, model, providerId);
      const supportsEffort = entry?.supportsEffort ?? isEffortSupported(model);
      const prevEffort =
        useAppStore.getState().effortLevel[APP_CHAT_SESSION_ID] ?? "auto";
      const nextEffort = !supportsEffort
        ? "auto"
        : normalizeReasoningLevel(
            prevEffort,
            model,
            reasoningVariantForModel(entry),
          );
      if (nextEffort !== prevEffort) {
        setEffortLevel(APP_CHAT_SESSION_ID, nextEffort);
        void setAppSetting(
          `effort_level:${APP_CHAT_SESSION_ID}`,
          nextEffort,
        ).catch(() => {});
      }
    },
    [disable1mContext, setEffortLevel, setSelectedModel],
  );

  const pendingStop = usePendingStop(APP_CHAT_SESSION_ID, onStop, running);
  const canSend = !running && !sending && !!draft.trim();

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key !== "Enter" || event.shiftKey) return;
    // WebKit can end composition just before dispatching the confirming Enter.
    if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
    event.preventDefault();
    if (canSend && !event.repeat) onSend();
  }

  const currentModel = registry.find(
    (m) =>
      m.id === selectedModel &&
      (m.providerId ?? "anthropic") === selectedProvider,
  );
  const modelLabel = formatComposerModelLabel(currentModel, selectedModel);
  const isExtraUsage = currentModel?.extraUsage ?? false;

  return (
    <div className={styles.composerRegion}>
      <div className={chatStyles.inputArea}>
        <div className={chatStyles.inputTextWrap}>
          <textarea
            ref={inputRef}
            className={chatStyles.input}
            rows={1}
            autoFocus={autoFocus}
            value={draft}
            placeholder={t("composer_placeholder")}
            aria-label={t("composer_placeholder")}
            aria-describedby={hintId}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={handleKeyDown}
          />
        </div>
        <div className={chatStyles.inputControls}>
          <div className={chatStyles.inputControlsLeft}>
            <div className={toolbarStyles.toolbar}>
              <div className={toolbarStyles.modelPillWrap}>
                <ToolbarPill
                  icon={<Icon name="generate" size={14} />}
                  label={modelLabel}
                  chevron
                  onClick={() => setModelOpen((v) => !v)}
                  ariaExpanded={modelOpen}
                  disabled={running}
                  title={
                    isExtraUsage
                      ? tChat("change_model_extra_usage")
                      : tChat("change_model")
                  }
                >
                  {isExtraUsage && (
                    <Icon
                      name="cost"
                      size={14}
                      className={toolbarStyles.extraUsage}
                    />
                  )}
                </ToolbarPill>
                {modelOpen && (
                  <ModelSelector
                    selected={selectedModel}
                    selectedProvider={selectedProvider}
                    onSelect={handleModelSelect}
                    onClose={() => setModelOpen(false)}
                  />
                )}
              </div>
              <ReasoningPill
                sessionId={APP_CHAT_SESSION_ID}
                disabled={running}
              />
            </div>
          </div>
          <div className={chatStyles.inputControlsRight}>
            {running ? (
              <Button
                variant="destructive"
                size="md"
                icon={<Icon name="stop" size={14} />}
                className={sendStyles.runningBtn}
                onClick={() => {
                  inputRef.current?.focus();
                  void pendingStop.run();
                }}
                aria-disabled={pendingStop.blocked ? true : undefined}
                aria-busy={pendingStop.pending ? true : undefined}
                aria-label={t("stop")}
                title={t("stop")}
              >
                {pendingStop.pending ? (
                  <LoadingLabel label={t("stop")} />
                ) : (
                  t("stop")
                )}
              </Button>
            ) : (
              <button
                type="button"
                className={sendStyles.sendBtn}
                disabled={!canSend}
                aria-label={t("send")}
                title={t("send")}
                onClick={() => {
                  inputRef.current?.focus();
                  onSend();
                }}
              >
                <Icon name="send" />
              </button>
            )}
          </div>
        </div>
      </div>
      <div id={hintId} className={styles.composerHint}>
        {running ? t("composer_running_hint") : t("composer_hint")}
      </div>
    </div>
  );
}
