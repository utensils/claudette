import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ask } from "@tauri-apps/plugin-dialog";
import { stopAgentBackgroundTask } from "../../services/tauri/pty";
import { useAppStore } from "../../stores/useAppStore";
import { AgentStatus, Button, Icon } from "../ui";
import { processElapsed, type AgentProcessRow } from "./agentsPanelModel";
import styles from "./AgentsPanel.module.css";

export function AgentProcessesSection({
  processes,
}: {
  processes: readonly AgentProcessRow[];
}) {
  const { t } = useTranslation("chat");
  const { t: common } = useTranslation("common");
  const now = useNow(processes.some((p) => p.status === "running"));

  async function stop(process: AgentProcessRow) {
    const ok = await ask(common("terminal_stop_task_confirm", { label: process.command }), {
      title: common("terminal_stop_task_title"),
      kind: "warning",
      okLabel: common("terminal_stop"),
      cancelLabel: common("cancel"),
    });
    if (!ok) return;
    try {
      await stopAgentBackgroundTask(process.sessionId, process.taskId);
    } catch (error) {
      useAppStore.getState().addToast(t("agents_stop_all_failed", { count: 1, error: String(error) }));
    }
  }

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
            <li key={`${p.sessionId}:${p.taskId}`} className={`${styles.row} ${styles.rowStatic}`}>
              <AgentStatus
                state={p.status}
                decorative={false}
                label={p.statusText ?? undefined}
              />
              <span className={styles.rowBody}>
                <span className={styles.command} title={p.command}>{p.command}</span>
                {p.summary && <span className={styles.summary}>{p.summary}</span>}
              </span>
              {elapsed && <span className={styles.meta}>{elapsed}</span>}
              {p.status === "running" && p.statusText !== "starting" && (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Icon name="stop" size={14} />}
                  aria-label={common("terminal_stop_background_task")}
                  title={common("terminal_stop_background_task")}
                  onClick={() => void stop(p)}
                />
              )}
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
