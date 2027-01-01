import { memo, useContext, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { ToolDisplayMode } from "../../../stores/slices/settingsSlice";
import type { WorkflowRunDetail } from "../../../types/workflowRuns";
import { makeChatMessage } from "../../../utils/chatMessage";
import { Button } from "../../ui";
import { ChatMessageBubble } from "../ChatMessageBubble";
import { ScrollContext } from "../ScrollContext";
import { BotRunCard } from "./BotRunCard";
import { WorkflowRunCard } from "../../workflows/run/WorkflowRunCard";
import { loadWorkflowRuns } from "./workflowRunsLoader";
import styles from "./Bots.module.css";

/**
 * A message to bots and the card with their answers. The message comes from
 * the run, not from the chat's messages, which the chat's agent can see.
 */
export const BotRunEntry = memo(function BotRunEntry({
  run,
  toolDisplayMode,
  searchQuery,
  resolveFilePath,
  openFile,
}: {
  run: WorkflowRunDetail;
  toolDisplayMode: ToolDisplayMode;
  searchQuery: string;
  resolveFilePath: (path: string) => string | null;
  openFile: (path: string) => boolean;
}) {
  const { handleContentChanged } = useContext(ScrollContext);
  // Follows new content only while the chat is already at its end.
  useEffect(() => {
    handleContentChanged();
  }, [run, handleContentChanged]);
  const message = useMemo(
    () =>
      run.message === null
        ? null
        : makeChatMessage({
            id: `bot-run:${run.id}`,
            workspaceId: run.workspace_id,
            sessionId: run.origin_session_id ?? "",
            role: "User",
            content: run.message,
            createdAt: run.created_at,
          }),
    [run.id, run.message, run.workspace_id, run.origin_session_id, run.created_at],
  );
  return (
    <>
      {message && (
        <ChatMessageBubble
          msg={message}
          showThinkingBlocks={false}
          toolDisplayMode={toolDisplayMode}
          searchQuery={searchQuery}
          isLatestAuthFailure={false}
          isResolvedAuthFailure={false}
          resolveFilePath={resolveFilePath}
          openFile={openFile}
        />
      )}
      {run.workflow ? (
        <WorkflowRunCard run={run} workflow={run.workflow} />
      ) : (
        <BotRunCard run={run} openFile={openFile} resolveFilePath={resolveFilePath} />
      )}
    </>
  );
});

/** Shown when the workspace's runs could not be read, so that a missing card
 *  is not taken for a message that was never sent. */
export function BotRunsLoadError({ workspaceId }: { workspaceId: string }) {
  const { t } = useTranslation(["chat", "common"]);
  const failed = useAppStore((s) => s.workflowRunsFailed[workspaceId] === true);
  if (!failed) return null;
  return (
    <div className={styles.loadError} role="alert">
      <span>{t("bot_runs_load_failed")}</span>
      <Button size="sm" variant="ghost" onClick={() => void loadWorkflowRuns(workspaceId)}>
        {t("common:retry")}
      </Button>
    </div>
  );
}
