import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { AgentStatus } from "../ui";
import { openAgentProcess, processElapsed, type AgentProcessRow } from "./agentsPanelModel";
import styles from "./AgentsPanel.module.css";

/** "Processes": background processes the agent started in this workspace,
 *  newest first. Clicking a row opens its terminal tab. */
export function AgentProcessesSection({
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
