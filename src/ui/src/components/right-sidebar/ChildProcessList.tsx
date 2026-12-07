import { useEffect, useMemo, useState, type CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import { useChildProcessSync } from "../../hooks/useChildProcessSync";
import { selectActiveSessionId, useAppStore } from "../../stores/useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import { buildProcessTree, processAgeSeconds } from "../../types/childProcesses";
import { focusProcessRows, processRowView, runningChildRunsByPid } from "../../utils/childRuns";
import { formatElapsedCompact } from "../../utils/format";
import { AgentStatus, Button } from "../ui";
import { useActiveChildRuns } from "./ChildRunList";
import styles from "./AgentsPanel.module.css";

/** Deepest indentation step; deeper processes line up with it. */
const MAX_DEPTH = 6;

/** "Running under this chat": the live descendants of the selected chat's
 * agent process, in the Processes row style. Renders nothing when there
 * are none. The launcher process of a running child run is shown under the
 * run's name. When agent CLIs or launchers are running, other processes
 * (MCP servers and other helpers) are collapsed behind a "show all"
 * toggle. */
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
    <section className={styles.section} aria-label={t("child_processes_aria")}>
      <h3 className={styles.sectionTitle}>
        {t("child_processes_title")}
        <span className={styles.count}>{tree.length}</span>
      </h3>
      <ul className={styles.rows}>
        {rows.map((node) => {
          const row = processRowView(node, runsByPid.get(node.process.pid));
          const age = processAgeSeconds(node.process, entry.snapshot, entry.receivedAt, now);
          const meta = [
            row.run ? t("child_runs_run_badge") : row.agent,
            row.name,
            t("child_processes_pid", { pid: row.pid }),
          ].filter((part): part is string => Boolean(part));
          return (
            <li
              key={row.pid}
              className={`${styles.row} ${styles.rowStatic} ${styles.nested}`}
              style={{ "--depth": Math.min(row.depth, MAX_DEPTH) } as CSSProperties}
              data-depth={row.depth}
              title={node.process.argv_summary || undefined}
            >
              {/* Every row is a live process; the section title says so. */}
              <AgentStatus state="running" decorative />
              <span className={styles.rowBody}>
                <span className={styles.command}>{row.command}</span>
                <span className={`${styles.metaLine} ${styles.mono}`}>{meta.join(" · ")}</span>
              </span>
              {age !== null && <span className={styles.meta}>{formatElapsedCompact(age)}</span>}
            </li>
          );
        })}
      </ul>
      {focused.hiddenCount > 0 && (
        <Button
          variant="ghost"
          size="sm"
          className={styles.toggle}
          aria-expanded={showAll}
          onClick={() => setShowAll((value) => !value)}
        >
          {showAll
            ? t("child_processes_show_agents")
            : t("child_processes_show_all", { count: focused.hiddenCount })}
        </Button>
      )}
    </section>
  );
}
