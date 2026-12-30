import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import {
  appChatReset,
  appChatSendMessage,
  appChatStop,
  type AppChatContext,
} from "../../services/tauri/appChat";
import { useAppStore } from "../../stores/useAppStore";
import { MessageMarkdown } from "../chat/MessageMarkdown";
import { PanelHeader } from "../shared/PanelHeader";
import { AgentStatus, Button, Icon, Mascot, type AgentStatusState, type IconName } from "../ui";
import { AppChatProposalCard } from "./AppChatProposalCard";
import { AppChatQuestionCard } from "./AppChatQuestionCard";
import { AppChatToolCallChip } from "./AppChatToolCallChip";
import styles from "./ClaudetteChat.module.css";

export interface ClaudetteChatBodyProps {
  mode: "view" | "drawer";
}

type StarterTextKey =
  | "starter_workspace_label"
  | "starter_workspace_desc"
  | "starter_workspace_prompt"
  | "starter_schedule_label"
  | "starter_schedule_desc"
  | "starter_schedule_prompt"
  | "starter_workflow_label"
  | "starter_workflow_desc"
  | "starter_workflow_prompt"
  | "starter_settings_label"
  | "starter_settings_desc"
  | "starter_settings_prompt";

interface StarterPrompt {
  id: string;
  icon: IconName;
  labelKey: StarterTextKey;
  descKey: StarterTextKey;
  promptKey: StarterTextKey;
}

const STARTER_PROMPTS: readonly StarterPrompt[] = [
  {
    id: "workspace",
    icon: "add",
    labelKey: "starter_workspace_label",
    descKey: "starter_workspace_desc",
    promptKey: "starter_workspace_prompt",
  },
  {
    id: "schedule",
    icon: "schedule",
    labelKey: "starter_schedule_label",
    descKey: "starter_schedule_desc",
    promptKey: "starter_schedule_prompt",
  },
  {
    id: "workflow",
    icon: "workflow",
    labelKey: "starter_workflow_label",
    descKey: "starter_workflow_desc",
    promptKey: "starter_workflow_prompt",
  },
  {
    id: "settings",
    icon: "settings",
    labelKey: "starter_settings_label",
    descKey: "starter_settings_desc",
    promptKey: "starter_settings_prompt",
  },
];

function statusToGlyphState(status: "idle" | "running" | "needs_attention"): AgentStatusState {
  if (status === "running") return "running";
  if (status === "needs_attention") return "needs-you";
  return "idle";
}

function ThinkingSection({ text, defaultOpen = false }: { text: string; defaultOpen?: boolean }) {
  const { t } = useTranslation("appChat");
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className={styles.thinkingBlock}>
      <button
        type="button"
        className={styles.collapsibleToggle}
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <Icon name="thinking" size={14} />
        <span>{t("thinking_label")}</span>
        <Icon name={open ? "chevron-down" : "chevron-right"} size={14} />
      </button>
      {open && <p className={styles.thinkingContent}>{text}</p>}
    </div>
  );
}

export function ClaudetteChatBody({ mode }: ClaudetteChatBodyProps) {
  const { t } = useTranslation("appChat");
  const appChat = useAppStore((s) => s.appChat);
  const resetAppChatLocal = useAppStore((s) => s.resetAppChatLocal);
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const selectedRepositoryId = useAppStore((s) => s.selectedRepositoryId);
  const workspaces = useAppStore((s) => s.workspaces);
  const repositories = useAppStore((s) => s.repositories);
  const openClaudetteChat = useAppStore((s) => s.openClaudetteChat);
  const openClaudetteChatDrawer = useAppStore((s) => s.openClaudetteChatDrawer);
  const closeClaudetteChatDrawer = useAppStore((s) => s.closeClaudetteChatDrawer);

  const [draft, setDraft] = useState("");
  const [localError, setLocalError] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);

  const activeContext = useMemo<AppChatContext>(() => {
    const ws = selectedWorkspaceId
      ? workspaces.find((w) => w.id === selectedWorkspaceId) ?? null
      : null;
    const repoId = ws?.repository_id ?? selectedRepositoryId ?? null;
    const repo = repoId ? repositories.find((r) => r.id === repoId) ?? null : null;
    return {
      active_repository_id: repo?.id ?? repoId,
      active_workspace_id: ws?.id ?? null,
      active_repository_name: repo?.name ?? null,
      active_workspace_name: ws?.name ?? null,
    };
  }, [selectedWorkspaceId, selectedRepositoryId, workspaces, repositories]);

  const contextLabel = useMemo(() => {
    if (activeContext.active_repository_name && activeContext.active_workspace_name) {
      return `${activeContext.active_repository_name} / ${activeContext.active_workspace_name}`;
    }
    return activeContext.active_repository_name ?? activeContext.active_workspace_name ?? null;
  }, [activeContext]);

  const isRunning = appChat.status === "running";
  const hasStreamingContent =
    isRunning ||
    appChat.streaming_text.length > 0 ||
    appChat.streaming_thinking.length > 0 ||
    appChat.active_tool_calls.length > 0;
  const isEmpty =
    appChat.messages.length === 0 &&
    appChat.proposals.length === 0 &&
    !appChat.pending_question &&
    !hasStreamingContent;

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    el.scrollTop = el.scrollHeight;
  }, [
    appChat.messages.length,
    appChat.streaming_text,
    appChat.streaming_thinking,
    appChat.active_tool_calls.length,
    appChat.proposals.length,
    appChat.pending_question,
  ]);

  const sendPrompt = useCallback(
    async (text: string) => {
      const trimmed = text.trim();
      if (!trimmed || sending || isRunning) return;
      setSending(true);
      setLocalError(null);
      try {
        await appChatSendMessage({
          content: trimmed,
          context: activeContext,
        });
        setDraft("");
      } catch (err) {
        setLocalError(err instanceof Error ? err.message : String(err));
      } finally {
        setSending(false);
      }
    },
    [activeContext, isRunning, sending],
  );

  const handleStop = useCallback(async () => {
    setLocalError(null);
    try {
      await appChatStop();
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  }, []);

  const handleReset = useCallback(async () => {
    setLocalError(null);
    try {
      await appChatReset();
      resetAppChatLocal();
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  }, [resetAppChatLocal]);

  const handleComposerKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void sendPrompt(draft);
    }
  };

  const headerLeft = (
    <div className={styles.headerTitleGroup}>
      <AgentStatus state={statusToGlyphState(appChat.status)} size="1x" />
      <h2 className={styles.headerTitle}>{t("title")}</h2>
      <span className={styles.ephemeralBadge}>{t("ephemeral_badge")}</span>
      {contextLabel && (
        <span className={styles.contextChip} title={contextLabel}>
          {contextLabel}
        </span>
      )}
    </div>
  );

  const headerRight = (
    <div className={styles.headerActions}>
      {mode === "drawer" ? (
        <Button
          variant="ghost"
          size="sm"
          icon={<Icon name="window" size={14} />}
          title={t("expand_to_view")}
          aria-label={t("expand_to_view")}
          onClick={openClaudetteChat}
        />
      ) : (
        <Button
          variant="ghost"
          size="sm"
          icon={<Icon name="rail" size={14} />}
          title={t("dock_to_drawer")}
          aria-label={t("dock_to_drawer")}
          onClick={openClaudetteChatDrawer}
        />
      )}
      <Button
        variant="ghost"
        size="sm"
        icon={<Icon name="chat-new" size={14} />}
        onClick={() => void handleReset()}
      >
        {t("new_chat")}
      </Button>
      {mode === "drawer" && (
        <Button
          variant="ghost"
          size="sm"
          icon={<Icon name="close" size={14} />}
          title={t("close_drawer")}
          aria-label={t("close_drawer")}
          onClick={closeClaudetteChatDrawer}
        />
      )}
    </div>
  );

  const displayedError = localError ?? appChat.error;

  return (
    <div className={styles.bodyRoot} data-testid={`claudette-chat-body-${mode}`}>
      {mode === "view" ? (
        <PanelHeader left={headerLeft} right={headerRight} />
      ) : (
        <header className={styles.drawerHeader}>
          {headerLeft}
          {headerRight}
        </header>
      )}

      <div className={styles.scrollArea} ref={scrollRef}>
        {isEmpty ? (
          <div className={styles.emptyState} data-testid="app-chat-empty-state">
            <Mascot pose="idle" size={48} />
            <h3 className={styles.emptyTitle}>{t("empty_title")}</h3>
            <p className={styles.emptySubtitle}>{t("empty_subtitle")}</p>
            <div className={styles.starterGrid}>
              {STARTER_PROMPTS.map((starter) => (
                <button
                  key={starter.id}
                  type="button"
                  className={styles.starterChip}
                  onClick={() => void sendPrompt(t(starter.promptKey))}
                >
                  <Icon name={starter.icon} size={16} className={styles.starterIcon} />
                  <span className={styles.starterText}>
                    <span className={styles.starterLabel}>{t(starter.labelKey)}</span>
                    <span className={styles.starterDesc}>{t(starter.descKey)}</span>
                  </span>
                </button>
              ))}
            </div>
          </div>
        ) : (
          <div className={styles.thread}>
            {appChat.messages.map((msg) => {
              if (msg.role === "user") {
                return (
                  <div key={msg.id} className={`${styles.message} ${styles.messageUser}`}>
                    <div className={styles.userContent}>{msg.content}</div>
                  </div>
                );
              }
              if (msg.role === "system") {
                return (
                  <div key={msg.id} className={`${styles.message} ${styles.messageSystem}`}>
                    <MessageMarkdown content={msg.content} />
                  </div>
                );
              }
              return (
                <div key={msg.id} className={`${styles.message} ${styles.messageAssistant}`}>
                  <div className={styles.messageHeader}>
                    <span>{t("role_assistant")}</span>
                  </div>
                  {msg.thinking && <ThinkingSection text={msg.thinking} />}
                  {msg.tool_calls.length > 0 && (
                    <div className={styles.toolList}>
                      {msg.tool_calls.map((tc) => (
                        <AppChatToolCallChip key={tc.tool_use_id} tool={tc} />
                      ))}
                    </div>
                  )}
                  {msg.content && <MessageMarkdown content={msg.content} />}
                </div>
              );
            })}

            {hasStreamingContent && (
              <div
                className={`${styles.message} ${styles.messageAssistant}`}
                data-testid="app-chat-streaming"
              >
                <div className={styles.messageHeader}>
                  <AgentStatus state="running" size="1x" decorative />
                  <span>{t("status_thinking")}</span>
                </div>
                {appChat.streaming_thinking && (
                  <ThinkingSection text={appChat.streaming_thinking} defaultOpen />
                )}
                {appChat.active_tool_calls.length > 0 && (
                  <div className={styles.toolList}>
                    {appChat.active_tool_calls.map((tc) => (
                      <AppChatToolCallChip key={tc.tool_use_id} tool={tc} />
                    ))}
                  </div>
                )}
                {appChat.streaming_text && <MessageMarkdown content={appChat.streaming_text} />}
              </div>
            )}

            {appChat.proposals.map((proposal) => (
              <AppChatProposalCard key={proposal.id} proposal={proposal} />
            ))}

            {appChat.pending_question && (
              <AppChatQuestionCard pendingQuestion={appChat.pending_question} />
            )}
          </div>
        )}
      </div>

      {displayedError && (
        <div className={styles.errorBanner} role="alert" data-testid="app-chat-error">
          <Icon name="warning" size={14} />
          <span>{displayedError}</span>
        </div>
      )}

      <div className={styles.composerWrap}>
        <div className={styles.composerBox}>
          <textarea
            className={styles.composerInput}
            rows={1}
            value={draft}
            placeholder={t("composer_placeholder")}
            aria-label={t("composer_placeholder")}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={handleComposerKeyDown}
          />
          {isRunning ? (
            <Button
              variant="destructive"
              size="sm"
              icon={<Icon name="stop" size={14} />}
              onClick={() => void handleStop()}
            >
              {t("stop")}
            </Button>
          ) : (
            <Button
              variant="primary"
              size="sm"
              icon={<Icon name="send" size={14} />}
              disabled={!draft.trim() || sending}
              onClick={() => void sendPrompt(draft)}
            >
              {t("send")}
            </Button>
          )}
        </div>
        <div className={styles.composerHint}>{t("composer_hint")}</div>
      </div>
    </div>
  );
}
