import { memo, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Icon, Surface } from "../ui";
import type { ScheduledTask } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import type { AgentStatusState } from "../../utils/agentStatusState";
import { PrTag } from "../sidebar/PrTag";
import { RepoIcon } from "../shared/RepoIcon";
import { MicroStats } from "../metrics";
import { findModelInRegistry, type Model } from "../chat/modelRegistry";
import { useWorkspaceElapsedSeconds } from "../../hooks/useWorkspaceElapsedSeconds";
import { formatCost, formatElapsedCompact } from "../../utils/format";
import { formatRunWhen, scheduleSummary, upcomingTaskTitle } from "../../utils/nextRunDisplay";
import { upcomingTasksForWorkspace } from "../../utils/workspaceNextTasks";
import styles from "./DashboardView.module.css";

/** Strip markdown syntax for a clean one-line preview. */
export function stripMarkdown(s: string): string {
  return s
    .replace(/```[\s\S]*?```/g, "[code]")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/\*([^*]+)\*/g, "$1")
    .replace(/__([^_]+)__/g, "$1")
    .replace(/_([^_]+)_/g, "$1")
    .replace(/^#{1,6}\s+/gm, "")
    .replace(/^\s*[-*+]\s+/gm, "")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/\n+/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

const NO_TASKS: readonly ScheduledTask[] = [];

const STATE_KEY = {
  running: "agent_status_running",
  "needs-you": "agent_status_needs_you",
  plan: "agent_status_plan",
  done: "agent_status_done",
  stopped: "agent_status_stopped",
  idle: "agent_status_idle",
  waiting: "agent_status_waiting",
  sleeping: "agent_status_sleeping",
} as const satisfies Record<AgentStatusState, string>;

const STATE_CLASS: Record<AgentStatusState, string> = {
  running: styles.stateRunning,
  "needs-you": styles.stateAsk,
  plan: styles.statePlan,
  done: styles.stateDone,
  stopped: styles.stateStopped,
  idle: styles.stateIdle,
  waiting: styles.stateWaiting,
  sleeping: styles.stateSleeping,
};

interface WorkspaceCardProps {
  workspaceId: string;
  status: AgentStatusState;
  /** Show the project in the branch line (off when grouped by project). */
  showRepo: boolean;
  /** USD for the selected range; undefined hides the figure. */
  cost: number | undefined;
  costTitle: string;
  registry: readonly Model[];
  onOpen: (workspaceId: string) => void;
}

/**
 * A workspace on the dashboard. Selects its own workspace, last message,
 * PR summary and model by id, so a message streaming into one workspace
 * re-renders only its card. Running cards get the pulse, not a border.
 */
export const WorkspaceCard = memo(function WorkspaceCard({
  workspaceId,
  status,
  showRepo,
  cost,
  costTitle,
  registry,
  onOpen,
}: WorkspaceCardProps) {
  const { t } = useTranslation();
  const { t: td, i18n } = useTranslation("dashboard");
  const ws = useAppStore((s) => s.workspaces.find((w) => w.id === workspaceId));
  const repo = useAppStore((s) =>
    ws ? s.repositories.find((r) => r.id === ws.repository_id) : undefined,
  );
  const baseBranch = useAppStore((s) => (ws ? s.defaultBranches[ws.repository_id] : undefined));
  const remoteName = useAppStore((s) =>
    ws?.remote_connection_id
      ? s.remoteConnections.find((c) => c.id === ws.remote_connection_id)?.name
      : undefined,
  );
  // The selected session's latest message once one arrives this run;
  // otherwise the workspace's last message from startup.
  const lastMsg = useAppStore((s) => {
    const sessionId = s.selectedSessionIdByWorkspaceId[workspaceId];
    return (sessionId ? s.lastMessages[sessionId] : undefined) ?? s.lastMessages[workspaceId];
  });
  const summary = useAppStore((s) => s.scmSummary[workspaceId]);
  const prNumber = useAppStore((s) => s.scmDetails[workspaceId]?.pull_request?.number);
  const modelId = useAppStore((s) => {
    const sessionId = s.selectedSessionIdByWorkspaceId[workspaceId];
    return sessionId ? s.selectedModel[sessionId] : undefined;
  });
  const providerId = useAppStore((s) => {
    const sessionId = s.selectedSessionIdByWorkspaceId[workspaceId];
    return sessionId ? s.selectedModelProvider[sessionId] : undefined;
  });
  // Only a waiting or sleeping card reads the task list: its soonest run.
  const scheduledTasks = useAppStore((s) =>
    status === "waiting" || status === "sleeping" ? s.scheduledTasks : NO_TASKS,
  );
  const next = useMemo(
    () => (ws ? upcomingTasksForWorkspace(scheduledTasks, ws)[0] : undefined),
    [scheduledTasks, ws],
  );
  const running = status === "running";
  const elapsed = useWorkspaceElapsedSeconds(workspaceId, running);

  if (!ws) return null;

  // The PR tag shows only at rest, as before.
  const showPr = !(status === "running" || status === "needs-you" || status === "plan" || status === "done");
  const stateWord = t(STATE_KEY[status]);
  const modelLabel = modelId ? findModelInRegistry(registry, modelId, providerId)?.label : undefined;
  const preview = lastMsg ? stripMarkdown(lastMsg.content) : "";

  return (
    <Surface
      as="button"
      level={2}
      // SurfaceProps takes HTMLAttributes, so no `type`; the card is never
      // inside a form, where the default "submit" would matter.
      className={styles.card}
      onClick={() => onOpen(ws.id)}
    >
      <span className={styles.cardHeader}>
        <AgentStatus state={status} decorative />
        <span className={styles.cardName}>{ws.name}</span>
        {showPr && <PrTag summary={summary} number={prNumber} className={styles.cardPr} />}
        <span className={`${styles.cardState} ${STATE_CLASS[status]}`}>
          {running
            ? td("card_state_elapsed", {
                state: stateWord,
                elapsed: formatElapsedCompact(elapsed),
              })
            : stateWord}
        </span>
      </span>
      <span className={styles.cardSub}>
        {showRepo && (
          <>
            {repo?.icon && <RepoIcon icon={repo.icon} size={12} className={styles.cardRepoIcon} />}
            <span className={styles.cardRepo}>{repo?.name ?? t("dashboard_unknown_repo")}</span>
            <span className={styles.cardSep}>·</span>
          </>
        )}
        <span className={styles.cardBranch}>{ws.branch_name}</span>
        {baseBranch && (
          <>
            <span className={styles.cardSep}>{">"}</span>
            <span className={styles.cardBase}>{baseBranch.replace(/^origin\//, "")}</span>
          </>
        )}
        {remoteName && (
          <span className={styles.remoteBadge}>
            <Icon name="web" size={12} />
            {remoteName}
          </span>
        )}
      </span>
      {next && (
        <span className={styles.cardNext}>
          <Icon name="schedule" size={14} />
          <span className={styles.cardNextWhen}>
            {td(status === "sleeping" ? "card_wakes" : "card_next_run", {
              when: formatRunWhen(next.atMs, Date.now(), i18n.language, { omitToday: true }),
            })}
          </span>
          <span className={styles.cardNextTask}>
            {upcomingTaskTitle(next.task)} · {scheduleSummary(next.task, td("card_schedule_once"))}
          </span>
        </span>
      )}
      {lastMsg ? (
        <span className={styles.cardLast}>
          <span className={styles.cardRole}>
            {lastMsg.role === "User"
              ? t("dashboard_role_user")
              : lastMsg.role === "Assistant"
                ? t("dashboard_role_assistant")
                : t("dashboard_role_system")}
            :
          </span>{" "}
          {preview.slice(0, 160)}
          {preview.length > 160 ? "..." : ""}
        </span>
      ) : (
        <span className={styles.cardLastEmpty}>{t("dashboard_no_messages")}</span>
      )}
      <span className={styles.cardFooter}>
        <MicroStats workspaceId={ws.id} label={td("card_micro_all_time")} />
        {modelLabel && <span className={styles.cardModel}>{modelLabel}</span>}
        {cost !== undefined && (
          <span className={styles.cardCost} title={costTitle}>
            {formatCost(cost)}
          </span>
        )}
      </span>
    </Surface>
  );
});
