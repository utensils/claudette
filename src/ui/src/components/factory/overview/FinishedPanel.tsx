import { AgentStatus } from "../../ui";
import { openUrl } from "../../../services/tauri";
import type { FactoryOverview, FinishedItem } from "../../../types/factory";
import { Panel } from "../shared/Panel";
import { useOverviewFormat } from "./useOverviewFormat";
import { TaskTitleLink } from "./TaskTitleLink";
import styles from "./FactoryOverview.module.css";

/** Which chip an unfinished row wears. Only an open approval ask waits on you;
 *  once you answer (approve or ask for changes) the task waits on the lead
 *  until it moves the stage. */
export function finishedChip(f: FinishedItem): "awaiting" | "changes_in_progress" | "changes_in_progress_theirs" | "with_lead" | null {
  if (f.stage === "done") return null;
  if (f.pending_approval_action_id != null) return "awaiting";
  if (!f.changes_requested) return "with_lead";
  return f.changes_requested_by_someone_else ? "changes_in_progress_theirs" : "changes_in_progress";
}

/** Merged work with its cycle time, fix rounds and cost; what waits on you comes first, with a chip. */
export function FinishedPanel({ factoryId, overview }: { factoryId: string; overview: FactoryOverview }) {
  const { t, usd, dur } = useOverviewFormat();
  const waiting = overview.finished.filter((f) => finishedChip(f) === "awaiting").length;
  const merged = overview.finished.filter((f) => f.stage === "done").length;
  const integration = overview.delivery_mode === "integration_branch";
  const count = integration
    ? waiting > 0
      ? t("finished.count_landed_waiting", { count: merged, waiting })
      : t("finished.count_landed", { count: merged })
    : waiting > 0
      ? t("finished.count_waiting", { merged, waiting })
      : t("finished.count", { merged });
  return (
    <Panel
      title={t("finished.title")}
      titleId="overview-finished-title"
      glyph={<AgentStatus state="done" decorative />}
      count={count}
      note={t("finished.note")}
    >
      {overview.finished.length === 0 ? (
        <p className={styles.empty}>{t("finished.empty")}</p>
      ) : (
        <ul className={styles.rows}>
          {overview.finished.map((f) => {
            const chip = finishedChip(f);
            const awaiting = chip === "awaiting";
            return (
              <li key={f.task_id} className={styles.row} data-task-id={f.task_id} data-awaiting={awaiting || undefined}>
                <AgentStatus state={awaiting ? "needs-you" : chip ? "idle" : "done"} decorative />
                <span className={styles.rowTitle}>
                  <TaskTitleLink factoryId={factoryId} taskId={f.task_id}>
                    {f.title}
                  </TaskTitleLink>
                </span>
                {chip && <span className={styles.chip}>{t(`finished.${chip}`)}</span>}
                {f.pr_number != null &&
                  (f.pr_url ? (
                    <button
                      type="button"
                      className={styles.linkBtn}
                      onClick={() => void openUrl(f.pr_url as string).catch(() => {})}
                      aria-label={t("finished.open_pr_aria", { pr: f.pr_number })}
                    >
                      PR #{f.pr_number}
                    </button>
                  ) : (
                    <span className={`${styles.mono} ${styles.dim}`}>PR #{f.pr_number}</span>
                  ))}
                <span className={`${styles.mono} ${styles.dim} ${styles.cell}`}>
                  {f.cycle_seconds != null ? dur(f.cycle_seconds) : ""}
                </span>
                <span className={`${styles.mono} ${styles.dim} ${styles.cell}`}>
                  {t("finished.fixes", { count: f.fix_rounds })}
                </span>
                <span className={`${styles.mono} ${styles.dim} ${styles.cell}`}>
                  {f.cost_usd > 0 ? usd(f.cost_usd) : ""}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </Panel>
  );
}
