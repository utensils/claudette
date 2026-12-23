import { memo, useState } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Surface } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import type { AgentStatusState } from "../../utils/agentStatusState";
import { useWorkspaceElapsedSeconds } from "../../hooks/useWorkspaceElapsedSeconds";
import { formatChurn, formatElapsedCompact } from "../../utils/format";
import { PrTag } from "../sidebar/PrTag";
import { liveCounts, type DashboardEntry, type NeedsYouItem } from "../dashboard/dashboardModel";
import { stripMarkdown } from "../dashboard/WorkspaceCard";
import { stripEntries, stripNeedsYouCount } from "./projectPageModel";
import styles from "./ProjectPage.module.css";

const STATE_KEY = {
  running: "agent_status_running",
  "needs-you": "agent_status_needs_you",
  plan: "agent_status_plan",
  done: "agent_status_done",
  stopped: "agent_status_stopped",
  idle: "agent_status_idle",
  sleeping: "agent_status_sleeping",
} as const satisfies Record<AgentStatusState, string>;

const STATE_CLASS: Record<AgentStatusState, string> = {
  running: styles.stateRunning,
  "needs-you": styles.stateAsk,
  plan: styles.statePlan,
  done: styles.stateDone,
  stopped: styles.stateStopped,
  idle: styles.stateIdle,
  sleeping: styles.stateSleeping,
};

interface ActiveWorkspaceStripProps {
  /** This project's active workspaces, in dashboard order. */
  entries: readonly DashboardEntry[];
  needsYou: readonly NeedsYouItem[];
  onOpen: (workspaceId: string) => void;
}

export function ActiveWorkspaceStrip({ entries, needsYou, onOpen }: ActiveWorkspaceStripProps) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const needYou = stripNeedsYouCount(entries);
  const { running } = liveCounts(entries);
  const summary = [
    needYou > 0 ? t("project_strip_needs_you", { count: needYou }) : null,
    running > 0 ? t("project_strip_running", { count: running }) : null,
  ]
    .filter(Boolean)
    .join(", ");
  const shown = stripEntries(entries, expanded);
  const hasMore = entries.length > stripEntries(entries, false).length;

  return (
    <section className={styles.strip} aria-labelledby="project-active-workspaces">
      <div className={styles.stripHeader}>
        <h2 id="project-active-workspaces" className={styles.sectionTitle}>
          {t("project_strip_title")}
        </h2>
        {summary && <span className={styles.sub}>{summary}</span>}
        {hasMore && (
          <button
            type="button"
            className={styles.showAll}
            aria-expanded={expanded}
            onClick={() => setExpanded((v) => !v)}
          >
            {expanded
              ? t("project_strip_show_fewer")
              : t("project_strip_show_all", { count: entries.length })}
          </button>
        )}
      </div>
      <ul className={styles.cards}>
        {shown.map((entry) => (
          <StripCard
            key={entry.id}
            entry={entry}
            question={needsYou.find((i) => i.workspaceId === entry.id && i.summary)?.summary}
            onOpen={onOpen}
          />
        ))}
      </ul>
    </section>
  );
}

const StripCard = memo(function StripCard({
  entry,
  question,
  onOpen,
}: {
  entry: DashboardEntry;
  /** The pending question or plan line, shown ahead of the last message. */
  question: string | undefined;
  onOpen: (workspaceId: string) => void;
}) {
  const { t } = useTranslation();
  const { id, status } = entry;
  const lastMsg = useAppStore((s) => {
    const sessionId = s.selectedSessionIdByWorkspaceId[id];
    return (sessionId ? s.lastMessages[sessionId] : undefined) ?? s.lastMessages[id];
  });
  const stats = useAppStore((s) => s.workspaceMetrics[id]);
  const scmSummary = useAppStore((s) => s.scmSummary[id]);
  const prNumber = useAppStore((s) => s.scmDetails[id]?.pull_request?.number);
  const running = status === "running";
  const elapsed = useWorkspaceElapsedSeconds(id, running);
  const activity =
    question ?? (lastMsg ? stripMarkdown(lastMsg.content).slice(0, 160) : "");
  const hasChurn = !!stats && (stats.additions > 0 || stats.deletions > 0);

  return (
    <li className={styles.cardItem}>
      <Surface as="button" level={2} className={styles.card} onClick={() => onOpen(id)}>
        <span className={styles.cardHeader}>
          <AgentStatus state={status} decorative />
          <span className={styles.cardName}>{entry.name}</span>
          <span className={`${styles.cardState} ${STATE_CLASS[status]}`}>
            {t(STATE_KEY[status])}
          </span>
        </span>
        <span className={styles.cardActivity}>{activity || t("dashboard_no_messages")}</span>
        <span className={styles.cardMeta}>
          {hasChurn && (
            <span>
              <span className={styles.added}>{formatChurn(stats.additions, "added")}</span>{" "}
              <span className={styles.removed}>{formatChurn(stats.deletions, "removed")}</span>
            </span>
          )}
          <PrTag summary={scmSummary} number={prNumber} />
          {running && <span>{formatElapsedCompact(elapsed)}</span>}
        </span>
      </Surface>
    </li>
  );
});
