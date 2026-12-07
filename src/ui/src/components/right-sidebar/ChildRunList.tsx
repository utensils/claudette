import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useChildRunSync } from "../../hooks/useChildRunSync";
import { useCopyToClipboard } from "../../hooks/useCopyToClipboard";
import { requestChildRunStop } from "../../services/tauri/childRuns";
import { selectActiveSessionId, useAppStore } from "../../stores/useAppStore";
import type { ChildRun } from "../../types/childRun";
import { subagentSessionKey } from "../../types/subagent";
import { CHILD_RUN_STATUS_STATE, childRunLabel, childRunMeta } from "../../utils/childRuns";
import { AgentStatus, Button, Icon } from "../ui";
import styles from "./AgentsPanel.module.css";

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

/** Stop request state for one run: pending while the request is in
 *  flight, `stop_requested` once the host has recorded it. */
function useChildRunStop(run: ChildRun) {
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stop = () => {
    setPending(true);
    setError(null);
    requestChildRunStop(run.id, run.session_id)
      .catch((err: unknown) => setError(String(err)))
      .finally(() => setPending(false));
  };
  return { stopping: run.stop_requested || pending, error, stop };
}

function LogPath({ path }: { path: string }) {
  const { t } = useTranslation("sidebar");
  const { copied, copy } = useCopyToClipboard();
  const label = copied ? t("child_runs_log_copied") : t("child_runs_copy_log");
  return (
    <span className={styles.log}>
      <span className={styles.logPath} title={path}>
        {path}
      </span>
      <Button
        variant="ghost"
        size="sm"
        className={styles.iconSmall}
        onClick={() => void copy(path)}
        aria-label={label}
        title={label}
      >
        <Icon name={copied ? "check" : "copy"} size={14} />
      </Button>
    </span>
  );
}

function ChildRunRow({ run, now }: { run: ChildRun; now: number }) {
  const { t } = useTranslation("sidebar");
  const label = childRunLabel(run);
  const meta = childRunMeta(run, now);
  const running = run.status === "running";
  const { stopping, error, stop } = useChildRunStop(run);
  const statusWord = running && stopping ? t("child_runs_stopping") : t(`child_runs_status_${run.status}`);
  const figures = [
    meta.elapsed,
    meta.exitCode !== null ? t("child_runs_exit_code", { code: meta.exitCode }) : null,
    meta.harness,
  ].filter((part): part is string => Boolean(part));
  return (
    <li className={`${styles.row} ${styles.rowStatic}`} data-status={run.status}>
      {/* The status word below names the state, so the glyph is decorative. */}
      <AgentStatus state={CHILD_RUN_STATUS_STATE[run.status]} decorative />
      <span className={styles.rowBody}>
        <span className={styles.name} title={run.command}>
          {label}
        </span>
        {run.summary && <span className={styles.summary}>{run.summary}</span>}
        <span className={styles.metaLine}>
          <span title={run.status === "lost" ? t("child_runs_lost_hint") : undefined}>{statusWord}</span>
          {figures.length > 0 && <span className={styles.mono}>{` · ${figures.join(" · ")}`}</span>}
        </span>
        {run.log_path && <LogPath path={run.log_path} />}
        {error && (
          <span className={styles.error} role="alert">
            {t("child_runs_stop_failed", { error })}
          </span>
        )}
      </span>
      {running && (
        <Button
          variant="ghost"
          size="sm"
          className={styles.iconOnly}
          disabled={stopping}
          aria-label={t("child_runs_stop_aria", { name: label })}
          title={stopping ? t("child_runs_stopping") : t("child_runs_stop")}
          onClick={stop}
        >
          <Icon name="stop" size={14} />
        </Button>
      )}
    </li>
  );
}

/** "Launched agents": runs a chat's scripts registered with `claudette
 * agent run`, in the sub-agent row pattern. Renders nothing when there are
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
    <section className={styles.section} aria-label={t("child_runs_aria")}>
      <h3 className={styles.sectionTitle}>
        {t("child_runs_title")}
        <span className={styles.count}>{runs.length}</span>
      </h3>
      <ul className={styles.rows}>
        {runs.map((run) => (
          <ChildRunRow key={run.id} run={run} now={now} />
        ))}
      </ul>
    </section>
  );
}
