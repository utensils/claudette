import { useEffect, useState } from "react";
import { Check, Copy, Square } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useChildRunSync } from "../../hooks/useChildRunSync";
import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import { requestChildRunStop } from "../../services/tauri/childRuns";
import { selectActiveSessionId, useAppStore } from "../../stores/useAppStore";
import { formatProcessAge } from "../../types/childProcesses";
import type { ChildRun } from "../../types/childRun";
import { subagentSessionKey } from "../../types/subagent";
import { childRunElapsedSeconds, childRunHarnessLabel, childRunLabel } from "../../utils/childRuns";
import taskStyles from "./TaskList.module.css";
import styles from "./ChildRunList.module.css";

const NO_RUNS: readonly ChildRun[] = [];

/** The selected chat's child runs (`claudette agent run`), oldest first. */
export function useActiveChildRuns(): readonly ChildRun[] {
  const sessionId = useAppStore(selectActiveSessionId);
  const connectionId = useAppStore((s) =>
    s.workspaces.find((ws) => ws.id === s.selectedWorkspaceId)?.remote_connection_id ?? null,
  );
  return useAppStore((s) =>
    sessionId ? (s.childRuns[subagentSessionKey(connectionId, sessionId)] ?? NO_RUNS) : NO_RUNS,
  );
}

function StopButton({ run, label }: { run: ChildRun; label: string }) {
  const { t } = useTranslation("sidebar");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stopping = run.stop_requested || pending;
  return (
    <>
      <button
        type="button"
        className={styles.stop}
        disabled={stopping}
        aria-label={t("child_runs_stop_aria", { name: label })}
        onClick={() => {
          setPending(true);
          setError(null);
          requestChildRunStop(run.id, run.session_id)
            .catch((err: unknown) => setError(String(err)))
            .finally(() => setPending(false));
        }}
      >
        <Square size={10} aria-hidden="true" />
        <span>{stopping ? t("child_runs_stopping") : t("child_runs_stop")}</span>
      </button>
      {error && (
        <div className={styles.error} role="alert">
          {t("child_runs_stop_failed", { error })}
        </div>
      )}
    </>
  );
}

function LogPath({ path }: { path: string }) {
  const { t } = useTranslation("sidebar");
  const { copied, copy } = useCopyToClipboard();
  return (
    <div className={styles.log}>
      <span className={styles.logPath} title={path}>
        {path}
      </span>
      <button
        type="button"
        className={styles.iconButton}
        onClick={() => void copy(path)}
        aria-label={copied ? t("child_runs_log_copied") : t("child_runs_copy_log")}
        title={copied ? t("child_runs_log_copied") : t("child_runs_copy_log")}
      >
        {copied ? <Check size={12} aria-hidden="true" /> : <Copy size={12} aria-hidden="true" />}
      </button>
    </div>
  );
}

function ChildRunRow({ run, now }: { run: ChildRun; now: number }) {
  const { t } = useTranslation("sidebar");
  const label = childRunLabel(run);
  const harness = childRunHarnessLabel(run.harness);
  const elapsed = childRunElapsedSeconds(run, now);
  return (
    <div className={styles.run} data-status={run.status}>
      <div className={styles.header}>
        {harness && <span className={styles.harness}>{harness}</span>}
        <span className={styles.name} title={run.command}>
          {label}
        </span>
        <span
          className={styles.status}
          data-status={run.status}
          title={run.status === "lost" ? t("child_runs_lost_hint") : undefined}
        >
          {t(`child_runs_status_${run.status}`)}
        </span>
        {run.exit_code !== null && run.status !== "running" && (
          <span className={styles.meta}>{t("child_runs_exit_code", { code: run.exit_code })}</span>
        )}
        {elapsed !== null && <span className={styles.elapsed}>{formatProcessAge(elapsed)}</span>}
      </div>
      {run.summary && <div className={styles.summary}>{run.summary}</div>}
      {run.log_path && <LogPath path={run.log_path} />}
      {run.status === "running" && <StopButton run={run} label={label} />}
    </div>
  );
}

/** "Launched agents" section of the Tasks panel: runs a chat's scripts
 * registered with `claudette agent run`. Renders nothing when there are
 * none. A remote chat's runs come from its paired host, without log paths. */
export function ChildRunList() {
  useChildRunSync();
  const { t } = useTranslation("sidebar");
  const runs = useActiveChildRuns();
  const hasRunning = runs.some((run) => run.status === "running");
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    if (!hasRunning) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [hasRunning]);

  if (runs.length === 0) return null;
  return (
    <section className={taskStyles.section} aria-label={t("child_runs_aria")}>
      <div className={taskStyles.sectionHeader}>
        <span>{t("child_runs_title")}</span>
        <span className={taskStyles.sectionMeta}>{runs.length}</span>
      </div>
      {runs.map((run) => (
        <ChildRunRow key={run.id} run={run} now={now} />
      ))}
    </section>
  );
}
