import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStickyScroll } from "../../hooks/useStickyScroll";
import {
  appChatReset,
  appChatStop,
  appChatSubmitAnswer,
  type AppChatContext,
} from "../../services/tauri/appChat";
import { useAppStore } from "../../stores/useAppStore";
import { AgentQuestionCard } from "../chat/AgentQuestionCard";
import { ChatErrorBanner } from "../chat/ChatErrorBanner";
import { ChatMessageBubble } from "../chat/ChatMessageBubble";
import chatStyles from "../chat/ChatPanel.module.css";
import { OverlayScrollbar } from "../chat/OverlayScrollbar";
import { ProcessingIndicator } from "../chat/ProcessingIndicator";
import { ScrollContext } from "../chat/ScrollContext";
import { ScrollToBottomPill } from "../chat/ScrollToBottomPill";
import { ThinkingBlock } from "../chat/ThinkingBlock";
import { ToolActivitiesSection } from "../chat/ToolActivitiesSection";
import { TurnFooter } from "../chat/TurnFooter";
import { PanelHeader } from "../shared/PanelHeader";
import {
  AgentStatus,
  Button,
  Icon,
  Mascot,
  type AgentStatusState,
  type IconName,
} from "../ui";
import {
  APP_CHAT_SESSION_ID,
  toAgentQuestion,
  toChatMessage,
  toToolActivity,
} from "./appChatAdapter";
import { AppChatCompletedTurnTools } from "./AppChatCompletedTurnTools";
import { AppChatComposer } from "./AppChatComposer";
import { AppChatProposalCard } from "./AppChatProposalCard";
import { AppChatStreamingMessage } from "./AppChatStreamingMessage";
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

const NO_FILE_PATH = () => null;
const NO_OPEN_FILE = () => false;

function statusToGlyphState(
  status: "idle" | "running" | "needs_attention",
): AgentStatusState {
  if (status === "running") return "running";
  if (status === "needs_attention") return "needs-you";
  return "idle";
}

export function ClaudetteChatBody({ mode }: ClaudetteChatBodyProps) {
  const { t } = useTranslation("appChat");
  const appChat = useAppStore((s) => s.appChat);
  const sendAppChatPrompt = useAppStore((s) => s.sendAppChatPrompt);
  const resetAppChatLocal = useAppStore((s) => s.resetAppChatLocal);
  const clearPromptStartTime = useAppStore((s) => s.clearPromptStartTime);
  const selectedWorkspaceId = useAppStore((s) => s.selectedWorkspaceId);
  const selectedRepositoryId = useAppStore((s) => s.selectedRepositoryId);
  const workspaces = useAppStore((s) => s.workspaces);
  const repositories = useAppStore((s) => s.repositories);
  const openClaudetteChat = useAppStore((s) => s.openClaudetteChat);
  const openClaudetteChatDrawer = useAppStore((s) => s.openClaudetteChatDrawer);
  const closeClaudetteChatDrawer = useAppStore(
    (s) => s.closeClaudetteChatDrawer,
  );
  const toolDisplayMode = useAppStore((s) => s.toolDisplayMode);
  const showThinkingBlocks = useAppStore(
    (s) => s.showThinkingBlocks[APP_CHAT_SESSION_ID] === true,
  );

  const [localError, setLocalError] = useState<string | null>(null);
  const messagesContainerRef = useRef<HTMLDivElement>(null);
  const processingRef = useRef<HTMLDivElement>(null);

  const {
    isAtBottom,
    scrollToBottom,
    handleContentChanged,
    markUserScrollIntent,
    suppressNextAutoScrollRef,
  } = useStickyScroll(messagesContainerRef);

  const scrollContextValue = useMemo(
    () => ({ handleContentChanged, suppressNextAutoScrollRef }),
    [handleContentChanged, suppressNextAutoScrollRef],
  );

  const { activeContext, activeRepoPath } = useMemo<{
    activeContext: AppChatContext;
    activeRepoPath: string | null;
  }>(() => {
    const ws = selectedWorkspaceId
      ? (workspaces.find((w) => w.id === selectedWorkspaceId) ?? null)
      : null;
    const repoId = ws?.repository_id ?? selectedRepositoryId ?? null;
    const repo = repoId
      ? (repositories.find((r) => r.id === repoId) ?? null)
      : null;
    return {
      activeContext: {
        active_repository_id: repo?.id ?? repoId,
        active_workspace_id: ws?.id ?? null,
        active_repository_name: repo?.name ?? null,
        active_workspace_name: ws?.name ?? null,
      },
      activeRepoPath: ws?.worktree_path ?? repo?.path ?? null,
    };
  }, [selectedWorkspaceId, selectedRepositoryId, workspaces, repositories]);

  const contextLabel = useMemo(() => {
    if (
      activeContext.active_repository_name &&
      activeContext.active_workspace_name
    ) {
      return `${activeContext.active_repository_name} / ${activeContext.active_workspace_name}`;
    }
    return (
      activeContext.active_repository_name ??
      activeContext.active_workspace_name ??
      null
    );
  }, [activeContext]);

  const isRunning = appChat.status === "running";
  const liveToolActivities = useMemo(
    () => appChat.active_tool_calls.map(toToolActivity),
    [appChat.active_tool_calls],
  );
  const adaptedMessages = useMemo(
    () => appChat.messages.map((msg) => ({ raw: msg, chat: toChatMessage(msg) })),
    [appChat.messages],
  );
  const adaptedQuestion = useMemo(
    () =>
      appChat.pending_question
        ? toAgentQuestion(appChat.pending_question)
        : null,
    [appChat.pending_question],
  );

  const hasStreamingContent =
    isRunning ||
    appChat.streaming_text.length > 0 ||
    appChat.streaming_thinking.length > 0 ||
    liveToolActivities.length > 0;
  const isEmpty =
    appChat.messages.length === 0 &&
    appChat.proposals.length === 0 &&
    !appChat.pending_question &&
    !hasStreamingContent;

  // Reset the elapsed timer whenever a turn finishes so the next turn starts at 0s.
  useEffect(() => {
    if (!isRunning) {
      clearPromptStartTime(APP_CHAT_SESSION_ID);
    }
  }, [isRunning, clearPromptStartTime]);

  const sendPrompt = useCallback(
    async (starter?: string) => {
      setLocalError(null);
      try {
        await sendAppChatPrompt(activeContext, starter);
      } catch (err) {
        setLocalError(err instanceof Error ? err.message : String(err));
      }
    },
    [activeContext, sendAppChatPrompt],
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
      clearPromptStartTime(APP_CHAT_SESSION_ID);
    } catch (err) {
      setLocalError(err instanceof Error ? err.message : String(err));
    }
  }, [clearPromptStartTime, resetAppChatLocal]);

  const handleAnswerQuestion = useCallback(
    async (answers: Record<string, string>, optionId?: string) => {
      const pending = appChat.pending_question;
      if (!pending) return;
      setLocalError(null);
      try {
        await (optionId === undefined
          ? appChatSubmitAnswer(pending.tool_use_id, answers)
          : appChatSubmitAnswer(pending.tool_use_id, answers, optionId));
      } catch (err) {
        setLocalError(err instanceof Error ? err.message : String(err));
      }
    },
    [appChat.pending_question],
  );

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

      <div className={chatStyles.messagesWrapper}>
        <ScrollContext.Provider value={scrollContextValue}>
          <OverlayScrollbar
            targetRef={messagesContainerRef}
            onUserScrollIntent={markUserScrollIntent}
          />
          <div
            className={`${chatStyles.messages} ${
              mode === "drawer" ? styles.drawerMessages : ""
            }`}
            ref={messagesContainerRef}
          >
            {isEmpty ? (
              <div
                className={styles.emptyState}
                data-testid="app-chat-empty-state"
              >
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
                      <Icon
                        name={starter.icon}
                        size={16}
                        className={styles.starterIcon}
                      />
                      <span className={styles.starterText}>
                        <span className={styles.starterLabel}>
                          {t(starter.labelKey)}
                        </span>
                        <span className={styles.starterDesc}>
                          {t(starter.descKey)}
                        </span>
                      </span>
                    </button>
                  ))}
                </div>
              </div>
            ) : (
              <>
                {adaptedMessages.map(({ raw, chat }, idx) => {
                  if (raw.role !== "assistant") {
                    return (
                      <ChatMessageBubble
                        key={raw.id}
                        msg={chat}
                        showThinkingBlocks={showThinkingBlocks}
                        toolDisplayMode={toolDisplayMode}
                        searchQuery=""
                        isLatestAuthFailure={false}
                        isResolvedAuthFailure={false}
                        resolveFilePath={NO_FILE_PATH}
                        openFile={NO_OPEN_FILE}
                      />
                    );
                  }

                  const hasBubbleBody =
                    raw.content.length > 0 ||
                    Boolean(raw.thinking && showThinkingBlocks);

                  return (
                    <React.Fragment key={raw.id}>
                      {raw.tool_calls.length > 0 && (
                        <AppChatCompletedTurnTools
                          msg={raw}
                          messageIndex={idx}
                          toolDisplayMode={toolDisplayMode}
                          worktreePath={activeRepoPath}
                        />
                      )}
                      {hasBubbleBody && (
                        <ChatMessageBubble
                          msg={chat}
                          showThinkingBlocks={showThinkingBlocks}
                          toolDisplayMode={toolDisplayMode}
                          searchQuery=""
                          isLatestAuthFailure={false}
                          isResolvedAuthFailure={false}
                          resolveFilePath={NO_FILE_PATH}
                          openFile={NO_OPEN_FILE}
                        />
                      )}
                      {raw.content.length > 0 && (
                        <TurnFooter
                          assistantText={raw.content}
                          className={chatStyles.messageTurnFooter}
                        />
                      )}
                    </React.Fragment>
                  );
                })}

                {liveToolActivities.length > 0 && (
                  <ToolActivitiesSection
                    sessionId={APP_CHAT_SESSION_ID}
                    toolDisplayMode={toolDisplayMode}
                    searchQuery=""
                    worktreePath={activeRepoPath}
                    activities={liveToolActivities}
                  />
                )}

                {appChat.streaming_thinking && showThinkingBlocks && (
                  <ThinkingBlock
                    content={appChat.streaming_thinking}
                    isStreaming={isRunning}
                    enableTypewriter
                    inline={toolDisplayMode === "inline"}
                  />
                )}

                {appChat.streaming_text && (
                  <AppChatStreamingMessage
                    content={appChat.streaming_text}
                    isStreaming={isRunning}
                  />
                )}

                {appChat.proposals.map((proposal) => (
                  <AppChatProposalCard key={proposal.id} proposal={proposal} />
                ))}

                {adaptedQuestion && (
                  <div data-testid="app-chat-question-card">
                    <AgentQuestionCard
                      key={adaptedQuestion.toolUseId}
                      question={adaptedQuestion}
                      onRespond={handleAnswerQuestion}
                    />
                  </div>
                )}

                {isRunning && !adaptedQuestion && (
                  <ProcessingIndicator
                    workspaceId={APP_CHAT_SESSION_ID}
                    isRunning={isRunning}
                    isCompacting={false}
                    processingRef={processingRef}
                  />
                )}
              </>
            )}

            {displayedError && (
              <div role="alert" data-testid="app-chat-error">
                <ChatErrorBanner
                  message={displayedError}
                  workspaceId={null}
                  sessionId={null}
                  onRecovered={() => setLocalError(null)}
                />
              </div>
            )}
          </div>
        </ScrollContext.Provider>
      </div>

      <ScrollToBottomPill
        visible={!isAtBottom && !isEmpty}
        onClick={scrollToBottom}
      />

      <AppChatComposer
        running={isRunning}
        autoFocus={!appChat.pending_question}
        onSend={() => void sendPrompt()}
        onStop={handleStop}
      />
    </div>
  );
}
