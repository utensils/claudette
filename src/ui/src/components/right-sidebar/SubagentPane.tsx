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
import { focusSubagentControl } from "../chat/focusSubagentControl";
import { groupToolActivitiesForDisplay } from "../chat/toolActivityGroups";
import { collapsedToolGroupKey } from "../chat/collapsedToolGroupKey";
import { StopAgentsButton } from "../chat/StopAgentButton";
import { SubagentDetails, subagentStatusKey } from "./SubagentDetails";
import styles from "./SubagentPane.module.css";

const NO_ACTIVITIES: readonly ToolActivity[] = [];
const NO_TURNS: readonly CompletedTurn[] = [];

const HIGHLIGHT_MS = 1_300;

function focusChatAgentRow(selector: string, attemptsLeft = 2): void {
  const row = document.querySelector<HTMLElement>(selector);
  if (!row) {
    if (attemptsLeft > 0) {
      requestAnimationFrame(() => focusChatAgentRow(selector, attemptsLeft - 1));
    }
    return;
  }
  row.scrollIntoView({ block: "nearest", behavior: "smooth" });
  delete row.dataset.highlighted;
  // Force reflow so clicking the same worker twice restarts the highlight.
  void row.offsetWidth;
  row.dataset.highlighted = "true";
  window.setTimeout(() => {
    if (row.dataset.highlighted === "true") delete row.dataset.highlighted;
  }, HIGHLIGHT_MS);
}

/**
 * The agents the parent session is waiting on: "Waiting on N agents", a
 * totals line, then one item per agent with its glyph, title, elapsed,
 * model, type, how long since it was last heard from (or "quiet 74s"), and
 * what it is doing in plain language. Selecting an item marks it with an
 * inset rule, switches to the chat tab if needed, expands the row (and any
 * collapsed rollup), scrolls it into view, and briefly highlights it. An agent
 * that waits for an answer goes to its card instead.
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
    const store = useAppStore.getState();
    if (workspaceId && sessionId) {
      store.clearActiveFileTab(workspaceId);
      store.selectSession(workspaceId, sessionId);
    }
    const toolUseId = item.activity?.toolUseId ?? item.run?.agent?.toolUseId;
    const waitsForAnswer = agentPaneItemHostStatus(item, runStatus) === "needs_approval";
    const focusCard = () =>
      waitsForAnswer && focusSubagentControl([item.run?.agent?.nativeId, toolUseId]);
    if (!toolUseId) {
      requestAnimationFrame(focusCard);
      return;
    }
    if (sessionId) {
      const lanes: readonly (readonly ToolActivity[])[] = [
        liveActivities,
        ...completedTurns.map((turn) => turn.activities),
      ];
      for (const lane of lanes) {
        const target = lane.find((a) => a.toolUseId === toolUseId);
        if (!target) continue;
        // Expand any collapsed `N agents` rollup and the agent row itself so
        // the jumped-to worker is visible and ready to inspect.
        const displayGroups = groupToolActivitiesForDisplay(lane, store.toolDisplayMode);
        const owner = displayGroups.find(
          (g) => g.kind === "agents" && g.activities.some((a) => a.toolUseId === toolUseId),
        );
        const rollupKey = owner ? collapsedToolGroupKey(owner.activities, "agents") : null;
        if (rollupKey) store.setCollapsedToolGroup(sessionId, rollupKey, false);
        const rowKey = collapsedToolGroupKey([target]);
        if (rowKey) store.setCollapsedToolGroup(sessionId, rowKey, false);
        break;
      }
    }
    const selector = `[data-agent-tool-use-id="${CSS.escape(toolUseId)}"]`;
    requestAnimationFrame(() => {
      if (!focusCard()) focusChatAgentRow(selector);
    });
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
            sessionId={sessionId}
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
  sessionId,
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
  sessionId?: string;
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
  const stopTaskId = running && sessionId ? effectiveActivity?.agentTaskId ?? null : null;

  return (
    <li
      className={selected ? `${styles.item} ${styles.itemSelected}` : styles.item}
      aria-label={tCommon("tasks_subagent_aria", { label: title })}
    >
      <div className={styles.itemRow}>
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
        {stopTaskId && sessionId && (
          <div className={styles.itemStop}>
            <StopAgentsButton
              sessionId={sessionId}
              taskIds={[stopTaskId]}
              mode="single"
              agentTitle={title}
              compact
            />
          </div>
        )}
      </div>
      {run?.agent && <SubagentDetails agent={run.agent} hideLastSeen hideSummary />}
      {run && renderRunTasks(run)}
    </li>
  );
}
