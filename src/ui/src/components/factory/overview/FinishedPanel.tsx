import { AgentStatus } from "../../ui";
import { openUrl } from "../../../services/tauri";
import type { FactoryOverview } from "../../../types/factory";
import { Panel } from "../shared/Panel";
import { useOverviewFormat } from "./useOverviewFormat";
import { TaskTitleLink } from "./TaskTitleLink";
import styles from "./FactoryOverview.module.css";

/** Merged work with its cycle time, fix rounds and cost; what waits on you comes first, with a chip. */
export function FinishedPanel({ factoryId, overview }: { factoryId: string; overview: FactoryOverview }) {
  const { t, usd, dur } = useOverviewFormat();
  const waiting = overview.finished.filter((f) => f.stage !== "done").length;
  const merged = overview.finished.length - waiting;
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
            const awaiting = f.stage !== "done";
            return (
              <li key={f.task_id} className={styles.row} data-task-id={f.task_id} data-awaiting={awaiting || undefined}>
                <AgentStatus state={awaiting ? "needs-you" : "done"} decorative />
                <span className={styles.rowTitle}>
                  <TaskTitleLink factoryId={factoryId} taskId={f.task_id}>
                    {f.title}
                  </TaskTitleLink>
                </span>
                {awaiting && (
                  <span className={styles.chip}>
                    {t(f.changes_requested ? "finished.changes_in_progress" : "finished.awaiting")}
                  </span>
                )}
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
