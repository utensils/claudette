import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { useWorkspaceTaskHistory } from "../../hooks/useWorkspaceTaskHistory";
import { AgentStatus } from "../ui";
import { TaskList } from "./TaskList";
import {
  deriveAgentProcesses,
  openAgentProcess,
  processElapsed,
  shouldShowTaskList,
  type AgentProcessRow,
} from "./agentsPanelModel";
import styles from "./AgentsPanel.module.css";

interface AgentsPanelProps {
  workspaceId: string;
  taskHistory: ReturnType<typeof useWorkspaceTaskHistory>;
}

/**
 * The right rail's Agents tab (stored id `tasks`): background processes
 * the agent started in this workspace, then the existing task list with
 * its sub-agent sections, current tasks and history.
 */
export function AgentsPanel({ workspaceId, taskHistory }: AgentsPanelProps) {
  // The whole map changes only when a background task is added, updated or
  // removed, not on streamed messages; derive this workspace's rows here.
  const bySession = useAppStore((s) => s.agentBackgroundTasksBySessionId);
  const processes = useMemo(
    () => deriveAgentProcesses(bySession, workspaceId),
    [bySession, workspaceId],
  );

  return (
    <div className={styles.panel}>
      {processes.length > 0 && (
        <ProcessesSection workspaceId={workspaceId} processes={processes} />
      )}
      {shouldShowTaskList(processes.length, taskHistory) && (
        <TaskList taskHistory={taskHistory} />
      )}
    </div>
  );
}

function ProcessesSection({
  workspaceId,
  processes,
}: {
  workspaceId: string;
  processes: readonly AgentProcessRow[];
}) {
  const { t } = useTranslation("chat");
  const now = useNow(processes.some((p) => p.status === "running"));

  const openProcess = (tabId: number) =>
    openAgentProcess(useAppStore.getState(), workspaceId, tabId);

  return (
    <section className={styles.section} aria-label={t("rail_processes_title")}>
      <h3 className={styles.sectionTitle}>
        {t("rail_processes_title")}
        <span className={styles.count}>{processes.length}</span>
      </h3>
      <ul className={styles.rows}>
        {processes.map((p) => {
          const elapsed = processElapsed(p, now);
          return (
            <li key={p.tabId}>
              <button
                type="button"
                className={styles.row}
                onClick={() => openProcess(p.tabId)}
                title={t("rail_process_open")}
              >
                <AgentStatus
                  state={p.status}
                  decorative={false}
                  label={p.statusText ?? undefined}
                />
                <span className={styles.rowBody}>
                  <span className={styles.command}>{p.command}</span>
                  {p.summary && <span className={styles.summary}>{p.summary}</span>}
                </span>
                {elapsed && <span className={styles.meta}>{elapsed}</span>}
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** Current time, refreshed every 15s while something is running so the
 *  elapsed column moves without re-rendering on every store change. */
function useNow(ticking: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    if (!ticking) return;
    const id = window.setInterval(() => setNow(Date.now()), 15_000);
    return () => window.clearInterval(id);
  }, [ticking]);
  return now;
}
