import { useTranslation } from "react-i18next";
import type { FactoryRun } from "../../../types/factory";
import { agentLabel } from "../factoryModel";
import { useFormatters } from "../dashboard/useFormatters";
import {
  busyBuckets,
  inWindow,
  percentAt,
  type TimeWindow,
  type WorkerBar,
  type WorkerTracks,
} from "./tracksModel";
import styles from "./WorkerRows.module.css";

interface WorkerRowsProps {
  model: WorkerTracks;
  win: TimeWindow;
  now: number;
  backends: readonly { id: string; label: string }[];
  /** A run with a live workspace opens its session on click. */
  canOpen: (run: FactoryRun) => boolean;
  onOpenRun: (run: FactoryRun) => void;
  /** A You bar opens the Overview tab, where the ask can be answered. */
  onOpenOverview: () => void;
}

const BAR_PX = 24;
const YOU_PX = 18;

function placement(start: number, end: number, win: TimeWindow) {
  const left = percentAt(start, win);
  return { left: `${left}%`, width: `${Math.max(0.6, percentAt(end, win) - left)}%` };
}

/**
 * The by-worker layout: a row per worker slot, then the lead, then you. A
 * bar's state is its outline (amber stalled, pink waiting on you), never
 * only its fill. After "now", dashed sketches show what starts next.
 */
export function WorkerRows({ model, win, now, backends, canOpen, onOpenRun, onOpenOverview }: WorkerRowsProps) {
  const { t } = useTranslation("factory");
  const fmt = useFormatters();
  const nowPct = percentAt(now, win);
  const showNow = nowPct > 0 && nowPct < 100;
  const nowLine = showNow ? <span className={styles.nowLine} style={{ left: `${nowPct}%` }} aria-hidden="true" /> : null;
  const buckets = busyBuckets(model.slots, win, now);
  const maxBusy = Math.max(1, model.slots.length);

  const describe = (bar: WorkerBar) =>
    [
      bar.suffix ? t("tracks.bar_title", { task: bar.taskTitle, suffix: t(`tracks.bar_suffix.${bar.suffix}`) }) : bar.taskTitle,
      t(`role_kind.${bar.run.role_kind}`),
      agentLabel(bar.run.backend_id, bar.run.model, backends, t("card.default_agent")),
      fmt.duration(bar.end - bar.start),
      bar.queued ? t("tracks.state.queued") : t(`tracks.state.${bar.state}`),
      ...(bar.run.workspace_id && !canOpen(bar.run) ? [t("tracks.workspace_gone")] : []),
    ].join(" · ");

  return (
    <ul className={styles.rows} aria-label={t("tracks.worker_rows_aria")}>
      {model.slots.map((bars, i) => (
        <li key={i} className={styles.row} data-slot={i + 1}>
          <span className={styles.label}>{t("tracks.slot", { n: i + 1 })}</span>
          <div className={styles.track} style={{ height: BAR_PX + 4 }}>
            {bars
              .filter((bar) => inWindow(bar.start, bar.end, win))
              .map((bar) => {
                const text = bar.suffix
                  ? t("tracks.bar_title", { task: bar.taskTitle, suffix: t(`tracks.bar_suffix.${bar.suffix}`) })
                  : bar.taskTitle;
                const reachable = canOpen(bar.run);
                return (
                  <button
                    key={bar.run.id}
                    type="button"
                    className={[styles.bar, styles[`bar_${bar.state}`], bar.queued && styles.barQueued]
                      .filter(Boolean)
                      .join(" ")}
                    style={{ ...placement(bar.start, bar.end, win), top: 2, height: BAR_PX }}
                    data-run-id={bar.run.id}
                    data-state={bar.state}
                    title={describe(bar)}
                    aria-label={describe(bar)}
                    aria-disabled={reachable ? undefined : true}
                    onClick={() => onOpenRun(bar.run)}
                  >
                    <span className={styles.barText}>{text}</span>
                    {bar.live && <span className={styles.tip} aria-hidden="true" />}
                  </button>
                );
              })}
            {model.upNext
              .filter((n) => n.slot === i + 1 && showNow)
              .map((n) => (
                <span
                  key={n.taskId}
                  className={styles.next}
                  style={{ ...placement(n.start, n.end, win), top: 2, height: BAR_PX }}
                  data-up-next={n.taskId}
                  title={t("tracks.next_aria", { task: n.title })}
                  aria-label={t("tracks.next_aria", { task: n.title })}
                >
                  <span className={styles.barText}>{t("tracks.next_bar", { task: n.title })}</span>
                </span>
              ))}
            {nowLine}
          </div>
        </li>
      ))}

      <li className={styles.row} data-lane="lead">
        <span className={styles.label}>{t("tracks.lead_row")}</span>
        <div className={styles.track} style={{ height: BAR_PX + 4 }}>
          {model.lead
            .filter((bar) => inWindow(bar.start, bar.end, win))
            .map((bar) => {
              const label = t("tracks.lead_bar_aria", { duration: fmt.duration(bar.end - bar.start) });
              const reachable = canOpen(bar.run);
              return (
                <button
                  key={bar.run.id}
                  type="button"
                  className={`${styles.bar} ${styles.bar_lead}`}
                  style={{ ...placement(bar.start, bar.end, win), top: 2, height: BAR_PX }}
                  data-run-id={bar.run.id}
                  title={label}
                  aria-label={label}
                  aria-disabled={reachable ? undefined : true}
                  onClick={() => onOpenRun(bar.run)}
                />
              );
            })}
          {nowLine}
        </div>
      </li>

      <li className={styles.row} data-lane="you">
        <span className={styles.label}>{t("tracks.you_row")}</span>
        <div className={styles.track} style={{ height: model.youRows * (YOU_PX + 2) + 4 }}>
          {model.you
            .filter((ask) => inWindow(ask.start, ask.end, win))
            .map((ask) => {
              const waited = fmt.duration(ask.end - ask.start);
              const text = t("tracks.you_bar", { label: ask.label, duration: waited });
              return (
                <button
                  key={ask.key}
                  type="button"
                  className={`${styles.bar} ${styles.bar_you} ${ask.approval ? "" : styles.barDashed}`}
                  style={{ ...placement(ask.start, ask.end, win), top: 2 + ask.row * (YOU_PX + 2), height: YOU_PX }}
                  data-you={ask.key}
                  title={t("tracks.you_bar_aria", { label: ask.label, duration: waited })}
                  aria-label={t("tracks.you_bar_aria", { label: ask.label, duration: waited })}
                  onClick={onOpenOverview}
                >
                  <span className={styles.barText}>{text}</span>
                </button>
              );
            })}
          {nowLine}
        </div>
      </li>

      <li className={styles.row} data-lane="busy">
        <span className={`${styles.label} ${styles.labelDim}`}>{t("tracks.busy_slots")}</span>
        <div className={`${styles.track} ${styles.strip}`} role="img" aria-label={t("tracks.busy_slots")}>
          {buckets.map((count, i) => (
            <span
              key={i}
              className={styles.bucket}
              data-count={count}
              style={{ height: `${(count / maxBusy) * 100}%` }}
              title={t("tracks.busy_bucket", { count })}
            />
          ))}
        </div>
      </li>
    </ul>
  );
}
