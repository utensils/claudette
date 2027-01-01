import { memo } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { repoAttention } from "./workspaceRowState";
import rowStyles from "./WorkspaceRow.module.css";

/**
 * Mono count of a repo's workspaces with a row badge (a question, a plan
 * to review, or an unread completion), for the repo group header; the
 * label says "to check" because it is not only questions. Dim until one
 * is waiting on a question, then `--badge-ask`. Renders nothing at zero.
 */
export const RepoAttentionCount = memo(function RepoAttentionCount({
  repositoryId,
}: {
  repositoryId: string;
}) {
  const { t } = useTranslation("sidebar");
  // Encoded as a primitive so streamed messages, which never change the
  // count, don't re-render the header.
  const encoded = useAppStore((s) => {
    const { count, ask } = repoAttention(
      repositoryId,
      s.workspaces,
      s.sessionsByWorkspace,
      s.unreadCompletions,
      s.liveAgentTasks,
      s.subagentRuns,
      s.activeWorkflowRuns,
    );
    return `${count}:${ask ? 1 : 0}`;
  });
  const [countText, askFlag] = encoded.split(":");
  const count = Number(countText);
  if (count === 0) return null;
  const label = t("repo_attention_count", { count });
  return (
    <span
      className={`${rowStyles.attentionCount} ${askFlag === "1" ? rowStyles.attentionAsk : ""}`}
      title={label}
      aria-label={label}
    >
      {count}
    </span>
  );
});
