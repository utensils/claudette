import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore, type CompletedTurn, type ToolActivity } from "../../stores/useAppStore";
import type { SubagentTaskRun, TaskRun } from "../../hooks/useTaskTracker";
import { useNow } from "../../hooks/useNow";
import { AgentStatus } from "../ui";
import { deriveSubagentRow, type SubagentModelInfo } from "../chat/subagentRowModel";
import { SubagentModelChip } from "../chat/SubagentModelChip";
import { AgentRecencyLabel } from "../chat/SubagentRowParts";
import { taskStateGlyph } from "../chat/TaskStateIcon";
import { formatDurationMs } from "../chat/chatHelpers";
import { formatTokens } from "../chat/formatTokens";
import { agentRecency } from "../../utils/agentSilence";
import { subagentStatusState } from "./agentsPanelModel";
import {
  agentPaneAction,
  agentPaneEffectiveActivity,
  agentPaneItemHostStatus,
  agentPaneItemRunning,
  agentPaneItems,
  agentPaneTotals,
  liveAgentGroup,
  runStatusByToolUse,
  type AgentPaneItem,
} from "./agentPaneModel";
import { groupToolActivitiesForDisplay } from "../chat/toolActivityGroups";
import { collapsedToolGroupKey } from "../chat/collapsedToolGroupKey";
import { SubagentDetails, subagentStatusKey } from "./SubagentDetails";
import styles from "./SubagentPane.module.css";

const NO_ACTIVITIES: readonly ToolActivity[] = [];
const NO_TURNS: readonly CompletedTurn[] = [];

/**
 * The agents the parent session is waiting on: "Waiting on N agents", a
 * totals line, then one item per agent with its glyph, title, elapsed,
 * model, type, how long since it was last heard from (or "quiet 74s"), and
 * what it is doing in plain language. Selecting an item marks it with an
 * inset rule and scrolls its row in the chat into view.
 */
export function SubagentPane({
  workspaceId,
  runs,
  historyRuns,
  renderRunTasks,
}: {
  workspaceId?: string;
  runs: readonly SubagentTaskRun[];
  /** Archived runs, whose host status (`disconnected` after a restart)
   *  outlives the stale status on their launching activity. */
  historyRuns?: readonly TaskRun[];
  /** The run's own checklist, rendered by the task list. */
  renderRunTasks: (run: SubagentTaskRun) => ReactNode;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tc } = useTranslation("chat");
  const sessionId = useAppStore((s) =>
    workspaceId ? s.selectedSessionIdByWorkspaceId[workspaceId] : undefined,
  );
  const liveActivities = useAppStore((s) =>
    sessionId ? s.toolActivities[sessionId] ?? NO_ACTIVITIES : NO_ACTIVITIES,
  );
  const completedTurns = useAppStore((s) =>
    sessionId ? s.completedTurns[sessionId] ?? NO_TURNS : NO_TURNS,
  );
  const worktreePath = useAppStore((s) =>
    workspaceId ? s.workspaces.find((w) => w.id === workspaceId)?.worktree_path ?? null : null,
  );
  const runStatus = useMemo(
    () => runStatusByToolUse([...(historyRuns ?? []), ...runs]),
    [runs, historyRuns],
  );
  const group = useMemo(
    () => liveAgentGroup(liveActivities, completedTurns, runStatus),
    [liveActivities, completedTurns, runStatus],
  );
  const items = useMemo(() => agentPaneItems(group.activities, runs), [group, runs]);
  const runningKeys = new Set(
    items.filter((item) => agentPaneItemRunning(item, group.live, runStatus)).map((item) => item.key),
  );
  const totals = agentPaneTotals(items, group.live, runStatus);
  const now = useNow(totals.running > 0);
  const [selected, setSelected] = useState<string | null>(null);

  if (items.length === 0) return null;

  const heading = totals.running > 0
    ? t("agent_waiting_on", { count: totals.running })
    : t("agent_count", { count: items.length });

  const select = (item: AgentPaneItem) => {
    setSelected(item.key);
    const toolUseId = item.activity?.toolUseId ?? item.run?.agent?.toolUseId;
    if (!toolUseId) return;
    const selector = `[data-agent-tool-use-id="${CSS.escape(toolUseId)}"]`;
    const row = document.querySelector(selector);
    if (row) {
      row.scrollIntoView({ block: "nearest", behavior: "smooth" });
      return;
    }
    if (!sessionId) return;
    // The row may be hidden inside a collapsed `N agents` rollup group:
    // expand that group and scroll once it mounts.
    const store = useAppStore.getState();
    const lanes: readonly (readonly ToolActivity[])[] = [
      liveActivities,
      ...completedTurns.map((turn) => turn.activities),
    ];
    for (const lane of lanes) {
      if (!lane.some((a) => a.toolUseId === toolUseId)) continue;
      const displayGroups = groupToolActivitiesForDisplay(lane, store.toolDisplayMode);
      const owner = displayGroups.find(
        (g) => g.kind === "agents" && g.activities.some((a) => a.toolUseId === toolUseId),
      );
      const groupKey = owner ? collapsedToolGroupKey(owner.activities, "agents") : null;
      if (groupKey) {
        store.setCollapsedToolGroup(sessionId, groupKey, false);
        requestAnimationFrame(() => {
          document.querySelector(selector)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
        });
      }
      break;
    }
  };

  return (
    <section className={styles.pane} aria-label={heading}>
      <div className={styles.header}>
        <span className={styles.heading}>{heading}</span>
      </div>
      <div className={styles.totals}>
        <span>
          <b>{totals.running}</b> {t("agent_totals_running")}
        </span>
        <span>
          <b>{totals.done}</b> {t("agent_totals_done")}
        </span>
        {totals.failed > 0 && (
          <span>
            <b>{totals.failed}</b> {t("agent_totals_failed")}
          </span>
        )}
        {totals.stopped > 0 && (
          <span>
            <b>{totals.stopped}</b> {t("agent_totals_stopped")}
          </span>
        )}
        {totals.tokens !== null && (
          <span>{tc("agent_tokens", { tokens: formatTokens(totals.tokens) })}</span>
        )}
      </div>
      <ul className={styles.items}>
        {items.map((item) => (
          <SubagentPaneItem
            key={item.key}
            item={item}
            runStatus={runStatus}
            running={runningKeys.has(item.key)}
            live={group.live}
            now={now}
            worktreePath={worktreePath}
            selected={selected === item.key}
            onSelect={() => select(item)}
            renderRunTasks={renderRunTasks}
          />
        ))}
      </ul>
    </section>
  );
}

function SubagentPaneItem({
  item,
  runStatus,
  running,
  live,
  now,
  worktreePath,
  selected,
  onSelect,
  renderRunTasks,
}: {
  item: AgentPaneItem;
  runStatus: ReadonlyMap<string, string>;
  running: boolean;
  live: boolean;
  now: number;
  worktreePath: string | null;
  selected: boolean;
  onSelect: () => void;
  renderRunTasks: (run: SubagentTaskRun) => ReactNode;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tCommon } = useTranslation();
  const effectiveActivity = agentPaneEffectiveActivity(item, runStatus);
  const row = effectiveActivity
    ? deriveSubagentRow(effectiveActivity, { live, now, worktreePath })
    : null;
  const run = item.run;
  const status = agentPaneItemHostStatus(item, runStatus);
  const finishedStatus =
    status ??
    (row?.state === "done"
      ? "completed"
      : row?.state === "error"
        ? "failed"
        : row?.state === "stopped"
          ? "stopped"
          : undefined);
  const glyph = status === "needs_approval"
    ? "needs-you"
    : row && (running || !status || row.state !== "progress")
      ? taskStateGlyph(row.state)
      : subagentStatusState(status);
  const title = row?.title ?? run?.label ?? "";
  const model: SubagentModelInfo | null = row?.model
    ?? (run?.agent?.model ? { id: run.agent.model, source: "provider" } : null);
  const lastEventAt = row?.lastEventAt ?? run?.agent?.updatedAt ?? null;
  const action = agentPaneAction(row, run, running);

  return (
    <li
      className={selected ? `${styles.item} ${styles.itemSelected}` : styles.item}
      aria-label={tCommon("tasks_subagent_aria", { label: title })}
    >
      <button
        type="button"
        className={styles.itemButton}
        aria-current={selected ? "true" : undefined}
        onClick={onSelect}
        title={run?.tooltip ?? title}
      >
        <span className={styles.line}>
          <AgentStatus state={glyph} decorative />
          <span className={styles.title}>{title}</span>
          {run && run.totalCount > 0 && (
            <span className={styles.count}>{run.completedCount}/{run.totalCount}</span>
          )}
          {row?.elapsedMs ? <span className={styles.elapsed}>{formatDurationMs(row.elapsedMs)}</span> : null}
        </span>
        <span className={`${styles.line} ${styles.meta}`}>
          {model && <SubagentModelChip model={model} subagentType={row?.subagentType} />}
          {row?.subagentType && <span className={styles.type}>{row.subagentType}</span>}
          <span className={styles.when}>
            {status === "needs_approval" ? (
              <span className={styles.attention}>{t(subagentStatusKey(status))}</span>
            ) : running ? (
              <AgentRecencyLabel recency={agentRecency(lastEventAt, now, true)} />
            ) : finishedStatus ? (
              t(subagentStatusKey(finishedStatus))
            ) : null}
          </span>
        </span>
        {action && <span className={styles.action}>{action}</span>}
      </button>
      {run?.agent && <SubagentDetails agent={run.agent} hideLastSeen hideSummary />}
      {run && renderRunTasks(run)}
    </li>
  );
}
