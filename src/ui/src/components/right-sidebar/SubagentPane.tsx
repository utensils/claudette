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
  agentPaneItemRunning,
  agentPaneItems,
  liveAgentGroup,
  runStatusByToolUse,
  type AgentPaneItem,
} from "./agentPaneModel";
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
  const runningCount = runningKeys.size;
  const now = useNow(runningCount > 0);
  const [selected, setSelected] = useState<string | null>(null);

  if (items.length === 0) return null;

  let tokens: number | null = null;
  for (const item of items) {
    const value = item.activity?.agentTotalTokens;
    if (typeof value === "number") tokens = (tokens ?? 0) + value;
  }
  const doneCount = items.length - runningCount;
  const heading = runningCount > 0
    ? t("agent_waiting_on", { count: runningCount })
    : t("agent_count", { count: items.length });

  const select = (item: AgentPaneItem) => {
    setSelected(item.key);
    const toolUseId = item.activity?.toolUseId ?? item.run?.agent?.toolUseId;
    if (!toolUseId) return;
    const row = document.querySelector(`[data-agent-tool-use-id="${CSS.escape(toolUseId)}"]`);
    row?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  };

  return (
    <section className={styles.pane} aria-label={heading}>
      <div className={styles.header}>
        <span className={styles.heading}>{heading}</span>
      </div>
      <div className={styles.totals}>
        <span>
          <b>{runningCount}</b> {t("agent_totals_running")}
        </span>
        <span>
          <b>{doneCount}</b> {t("agent_totals_done")}
        </span>
        {tokens !== null && <span>{tc("agent_tokens", { tokens: formatTokens(tokens) })}</span>}
      </div>
      <ul className={styles.items}>
        {items.map((item) => (
          <SubagentPaneItem
            key={item.key}
            item={item}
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
  running,
  live,
  now,
  worktreePath,
  selected,
  onSelect,
  renderRunTasks,
}: {
  item: AgentPaneItem;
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
  const row = item.activity ? deriveSubagentRow(item.activity, { live, now, worktreePath }) : null;
  const run = item.run;
  const status = run?.agent?.status;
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
            ) : status ? (
              t(subagentStatusKey(status))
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
