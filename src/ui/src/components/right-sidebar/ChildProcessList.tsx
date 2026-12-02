import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useChildProcessSync } from "../../hooks/useChildProcessSync";
import { selectActiveSessionId, useAppStore } from "../../stores/useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import {
  agentCliLabel,
  buildProcessTree,
  formatProcessAge,
  processAgeSeconds,
} from "../../types/childProcesses";
import { focusProcessRows, childRunLabel, runningChildRunsByPid } from "../../utils/childRuns";
import { useActiveChildRuns } from "./ChildRunList";
import taskStyles from "./TaskList.module.css";
import styles from "./ChildProcessList.module.css";

/** "Running processes" section of the Tasks panel: the live descendants of
 * the selected chat's agent process. Renders nothing when there are none.
 * The launcher process of a running child run is shown under the run's
 * name. When agent CLIs or launchers are running, other processes (MCP
 * servers and other helpers) are collapsed behind a "show all" toggle. */
export function ChildProcessList() {
  useChildProcessSync();
  const { t } = useTranslation("sidebar");
  const sessionId = useAppStore(selectActiveSessionId);
  const connectionId = useAppStore((s) =>
    s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId)?.remote_connection_id ?? null,
  );
  const entry = useAppStore((s) =>
    sessionId ? s.childProcesses[subagentSessionKey(connectionId, sessionId)] : undefined,
  );
  const tree = useMemo(() => buildProcessTree(entry?.snapshot.processes ?? []), [entry]);
  const runs = useActiveChildRuns();
  const runsByPid = useMemo(() => runningChildRunsByPid(runs), [runs]);
  const focused = useMemo(() => focusProcessRows(tree, new Set(runsByPid.keys())), [tree, runsByPid]);
  // UI-only, not persisted: collapsing is a reading aid for this view.
  const [showAll, setShowAll] = useState(false);
  const rows = showAll ? tree : focused.rows;
  const [now, setNow] = useState(() => Date.now());
  const hasRows = tree.length > 0;
  useEffect(() => {
    if (!hasRows) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [hasRows]);

  if (!entry || !hasRows) return null;
  return (
    <section className={taskStyles.section} aria-label={t("child_processes_aria")}>
      <div className={taskStyles.sectionHeader}>
        <span>{t("child_processes_title")}</span>
        <span className={taskStyles.sectionMeta}>{tree.length}</span>
      </div>
      {rows.map(({ process, depth }) => {
        const agent = agentCliLabel(process.agent_cli);
        const run = runsByPid.get(process.pid);
        const age = processAgeSeconds(process, entry.snapshot, entry.receivedAt, now);
        return (
          <div
            key={process.pid}
            className={styles.row}
            style={{ paddingInlineStart: 8 + Math.min(depth, 6) * 12 }}
            title={[t("child_processes_pid", { pid: process.pid }), process.argv_summary]
              .filter(Boolean)
              .join("\n")}
          >
            {agent && <span className={styles.agent}>{agent}</span>}
            {run ? (
              <>
                <span className={styles.run}>{t("child_runs_run_badge")}</span>
                <span className={styles.runName}>{childRunLabel(run)}</span>
              </>
            ) : (
              <>
                <span className={styles.name}>{process.name}</span>
                {process.argv_summary && <span className={styles.argv}>{process.argv_summary}</span>}
              </>
            )}
            {age !== null && <span className={styles.age}>{formatProcessAge(age)}</span>}
          </div>
        );
      })}
      {focused.hiddenCount > 0 && (
        <button
          type="button"
          className={styles.toggle}
          aria-expanded={showAll}
          onClick={() => setShowAll((value) => !value)}
        >
          {showAll
            ? t("child_processes_show_agents")
            : t("child_processes_show_all", { count: focused.hiddenCount })}
        </button>
      )}
    </section>
  );
}
