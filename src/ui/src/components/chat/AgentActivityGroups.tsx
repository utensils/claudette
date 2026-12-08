import { memo, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore, type ToolActivity } from "../../stores/useAppStore";
import groupStyles from "./ToolCallGroup.module.css";
import { activityMatchesSearch } from "./agentToolCallRendering";
import { agentTaskState, isAgentRunningState, withHostAgentStatus } from "./agentActivityDisplay";
import { useHostAgentStatuses } from "../../hooks/useHostAgentStatus";
import rowStyles from "./SubagentRow.module.css";
import { formatDurationMs } from "./chatHelpers";
import { summarizeAgentGroup } from "./agentGroupSummary";
import { useNow } from "../../hooks/useNow";
import { stopAgentBackgroundTask } from "../../services/tauri/pty";
import { debugChat } from "../../utils/chatDebug";
import { Button, Icon } from "../ui";
import { AgentToolCallGroup } from "./AgentToolCallGroup";
import { collapsedToolGroupKey } from "./collapsedToolGroupKey";
import { DisclosureHeader } from "./DisclosureHeader";
import { formatTokens } from "./formatTokens";
import type { TaskState } from "./TaskStateIcon";
import { TaskStateIcon } from "./TaskStateIcon";
import { useCollapsedToolGroup } from "./useCollapsedToolGroup";

/**
 * One Agent activity with a store-backed collapse toggle. The header label
 * and progress row (status / count / usage) stay visible while collapsed;
 * only the nested transcript is hidden — live agents run for minutes and a
 * glance should show whether they're making progress.
 *
 * Persists under `agent:<toolUseId>` in `collapsedToolGroupsBySession`, the
 * same key the completed-turn path reads, so the user's choice survives the
 * running→completed transition.
 */
export const CollapsibleAgentActivity = memo(function CollapsibleAgentActivity({
  sessionId,
  activity,
  searchQuery,
  worktreePath,
  live = false,
}: {
  sessionId: string;
  activity: ToolActivity;
  searchQuery: string;
  worktreePath?: string | null;
  live?: boolean;
}) {
  const groupKey = collapsedToolGroupKey([activity]);
  const [collapsed, setCollapsed] = useCollapsedToolGroup(sessionId, groupKey, true);
  // Force-expand on a search hit: marks need a mounted DOM target.
  // `activityMatchesSearch` walks `agentToolCalls`, so a query matching an
  // agent-internal call still pops the parent open.
  const queryHasMatch =
    !!searchQuery && activityMatchesSearch(activity, searchQuery, worktreePath);
  const isCollapsed = !queryHasMatch && collapsed;
  // Persist the *visible* state's inverse, not `!collapsed`: clicking a
  // search-forced-open header means "hide this", and must not silently
  // flip the stored override so the agent springs open once search clears.
  const toggle = () => setCollapsed(!isCollapsed);

  return (
    <AgentToolCallGroup
      activity={activity}
      searchQuery={searchQuery}
      worktreePath={worktreePath}
      collapsed={isCollapsed}
      onToggle={toggle}
      live={live}
    />
  );
});

const ROLLUP_STATE_ORDER: readonly TaskState[] = [
  "progress",
  "done",
  "error",
  "stopped",
  "queued",
];

/**
 * Rollup for a fan-out of consecutive Agent calls: one header with a status
 * glyph per agent, "N agents", per-state counts, total tokens, elapsed and
 * Stop all; each agent below as its own collapsible row. Collapse is owned
 * by the caller (store-backed while live, turn-level while completed) so
 * both paths share one key (`agents:<firstToolUseId>`).
 */
export const AgentRollupGroup = memo(function AgentRollupGroup({
  sessionId,
  activities: savedActivities,
  collapsed,
  onToggle,
  searchQuery,
  worktreePath,
  live = false,
}: {
  sessionId: string;
  activities: readonly ToolActivity[];
  collapsed: boolean;
  onToggle: () => void;
  searchQuery: string;
  worktreePath?: string | null;
  live?: boolean;
}) {
  const { t } = useTranslation("chat");
  const bodyId = useId();
  const hostStatuses = useHostAgentStatuses(
    savedActivities.map((a) => a.toolUseId),
    sessionId,
  );
  const activities = useMemo(
    () => savedActivities.map((a, i) => withHostAgentStatus(a, hostStatuses[i])),
    [savedActivities, hostStatuses],
  );
  const anyRunning = activities.some((a) => isAgentRunningState(agentTaskState(a, live)));
  const now = useNow(anyRunning);
  const summary = summarizeAgentGroup(activities, { live, now });

  const stateLabel = (state: TaskState, count: number): string => {
    switch (state) {
      case "progress":
        return t("agents_running", { count });
      case "done":
        return t("agents_done", { count });
      case "error":
        return t("agents_failed", { count });
      case "stopped":
        return t("agents_stopped", { count });
      default:
        return t("agents_queued", { count });
    }
  };

  const queryHasMatch =
    !!searchQuery &&
    activities.some((activity) =>
      activityMatchesSearch(activity, searchQuery, worktreePath),
    );
  const isExpanded = queryHasMatch || !collapsed;
  const label = t("agents_group_label", { count: activities.length });

  return (
    <div className={groupStyles.turnSummary} data-tool-group>
      <div className={rowStyles.groupHeaderBar}>
        <DisclosureHeader
          className={groupStyles.turnHeader}
          expanded={isExpanded}
          onToggle={onToggle}
          ariaLabel={
            isExpanded
              ? t("disclosure_collapse_aria", { label })
              : t("disclosure_expand_aria", { label })
          }
          ariaControls={bodyId}
        >
          <span className={rowStyles.groupGlyphs} aria-hidden="true">
            {summary.states.map((state, index) => (
              <TaskStateIcon key={index} state={state} />
            ))}
          </span>
          <span className={groupStyles.turnLabel}>{label}</span>
          <span className={rowStyles.groupCounts}>
            {ROLLUP_STATE_ORDER.filter((state) => summary.counts.has(state))
              .map((state) => stateLabel(state, summary.counts.get(state) ?? 0))
              .join(" · ")}
          </span>
          <span className={rowStyles.groupStats}>
            {summary.tokens !== null && (
              <span>{t("agent_tokens", { tokens: formatTokens(summary.tokens) })}</span>
            )}
            {summary.elapsedMs !== null && summary.elapsedMs > 0 && (
              <span className={rowStyles.groupElapsed}>{formatDurationMs(summary.elapsedMs)}</span>
            )}
          </span>
        </DisclosureHeader>
        <StopAllAgentsButton sessionId={sessionId} taskIds={summary.stoppableTaskIds} />
      </div>
      {isExpanded && (
        <div id={bodyId} className={rowStyles.groupBody}>
          {activities.map((activity) => (
            <CollapsibleAgentActivity
              key={activity.toolUseId}
              sessionId={sessionId}
              activity={activity}
              searchQuery={searchQuery}
              worktreePath={worktreePath}
              live={live}
            />
          ))}
        </div>
      )}
    </div>
  );
});

/** Stop every running agent in the group through the same path as a
 *  background task's stop button. Hidden when nothing can be stopped. */
function StopAllAgentsButton({
  sessionId,
  taskIds,
}: {
  sessionId: string;
  taskIds: readonly string[];
}) {
  const { t } = useTranslation("chat");
  const [stopping, setStopping] = useState(false);
  if (taskIds.length === 0) return null;
  const stopAll = () => {
    setStopping(true);
    void Promise.allSettled(
      taskIds.map((taskId) => stopAgentBackgroundTask(sessionId, taskId)),
    ).then((results) => {
      setStopping(false);
      const failures = results.filter(
        (result): result is PromiseRejectedResult => result.status === "rejected",
      );
      if (failures.length === 0) return;
      for (const failure of failures) {
        debugChat("agents", "stop agent failed", { error: String(failure.reason) });
      }
      useAppStore.getState().addToast(
        t("agents_stop_all_failed", { count: failures.length, error: String(failures[0].reason) }),
      );
    });
  };
  return (
    <Button
      variant="secondary"
      size="sm"
      icon={<Icon name="stop" size={12} />}
      disabled={stopping}
      onClick={stopAll}
      aria-label={t("agents_stop_all_aria", { count: taskIds.length })}
    >
      {t("agents_stop_all")}
    </Button>
  );
}
