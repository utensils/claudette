import { memo } from "react";
import { AgentStatus, Icon } from "../ui";
import { type DayLane, minuteOfDay, startOfDay } from "./calendarModel";
import { type TaskContext, formatTime, taskTitle } from "./calendarFormat";
import { FireCard } from "./FireCard";
import styles from "./SchedulerCalendar.module.css";

/** Above this many fires a lane draws thin ticks instead of squares. */
const TICK_THRESHOLD = 24;

export interface SchedulerDayViewProps {
  lanes: DayLane[];
  day: Date;
  now: number;
  ctx: TaskContext;
  selectedKey: string | null;
  onSelect: (key: string | null) => void;
}

const pct = (ms: number) => `${(minuteOfDay(ms) / (24 * 60)) * 100}%`;

/** One lane per task across 24 hours: every fire of a busy loop is
 *  readable here. Selecting a lane opens its card. */
export const SchedulerDayView = memo(function SchedulerDayView({
  lanes,
  day,
  now,
  ctx,
  selectedKey,
  onSelect,
}: SchedulerDayViewProps) {
  const { t, lang } = ctx;
  const isToday = startOfDay(now).getTime() === day.getTime();
  const nowPct = `${(minuteOfDay(now) / (24 * 60)) * 100}%`;

  return (
    <div className={styles.day} role="region" aria-label={t("view_day")}>
      <div className={`${styles.dayRow} ${styles.dayAxis}`} aria-hidden="true">
        <div className={`${styles.laneHead} ${styles.laneHeadStatic}`} />
        <div className={styles.track}>
          {Array.from({ length: 8 }, (_, i) => i * 3).map((h) => (
            <span key={h} className={styles.axisLabel} style={{ left: `${(h / 24) * 100}%` }}>
              {String(h).padStart(2, "0")}:00
            </span>
          ))}
        </div>
      </div>
      <div style={{ position: "relative" }}>
        {lanes.length === 0 && <p className={styles.dayEmpty}>{t("day_empty")}</p>}
        {lanes.map((lane) => (
          <Lane
            key={lane.taskId}
            lane={lane}
            ctx={ctx}
            now={now}
            selected={selectedKey === `lane:${lane.taskId}`}
            onSelect={onSelect}
          />
        ))}
        <div className={styles.dayOverlay} aria-hidden="true">
          <div className={styles.laneHead} />
          <div className={styles.track}>
            {Array.from({ length: 7 }, (_, i) => (i + 1) * 3).map((h) => (
              <i key={h} className={styles.vline} style={{ left: `${(h / 24) * 100}%` }} />
            ))}
            {isToday && (
              <div className={styles.vnow} style={{ left: nowPct }}>
                <span className={styles.nowLabel}>{formatTime(now, lang)}</span>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
});

function Lane({
  lane,
  ctx,
  now,
  selected,
  onSelect,
}: {
  lane: DayLane;
  ctx: TaskContext;
  now: number;
  selected: boolean;
  onSelect: (key: string | null) => void;
}) {
  const task = ctx.byId.get(lane.taskId);
  if (!task) return null;
  const { t } = ctx;
  const status = ctx.statusOf(task);
  const loop = task.kind === "cron" && task.recurring;
  const dense = lane.fires.length + lane.runs.length > TICK_THRESHOLD;
  const sub = lane.paused
    ? t("lane_paused", { schedule: task.human_schedule ?? task.cron_expr ?? "" })
    : loop
      ? (task.human_schedule ?? task.cron_expr ?? "")
      : t("mode_one_shot");
  const failing = status === "failing" || status === "disabled";
  const key = `lane:${lane.taskId}`;

  return (
    <div className={styles.dayRow} style={{ position: "relative" }}>
      <button
        type="button"
        className={`${styles.laneHead} ${selected ? styles.laneHeadSelected : ""}`}
        aria-expanded={selected}
        onClick={(e) => {
          e.currentTarget.focus();
          onSelect(selected ? null : key);
        }}
      >
        {status === "running" ? (
          <AgentStatus state="running" />
        ) : (
          <Icon name={loop ? "repeat" : "schedule"} size={14} />
        )}
        <span className={styles.laneText}>
          <span className={styles.laneName}>{taskTitle(task)}</span>
          <span className={`${styles.laneSub} ${failing ? styles.laneSubWarn : ""}`}>{sub}</span>
        </span>
      </button>
      <div className={styles.track} aria-hidden="true">
        {lane.runs.map((r) =>
          dense ? (
            <i
              key={`r${r.atMs}`}
              className={`${styles.tick} ${r.ok ? styles.tickPast : styles.tickBad}`}
              style={{ left: pct(r.atMs) }}
            />
          ) : (
            <span
              key={`r${r.atMs}`}
              className={[
                styles.mark,
                loop ? "" : styles.markOneShot,
                r.ok ? styles.markOk : styles.markBad,
              ].join(" ")}
              style={{ left: pct(r.atMs) }}
            />
          ),
        )}
        {lane.fires.map((ms) =>
          dense ? (
            <i key={`f${ms}`} className={styles.tick} style={{ left: pct(ms) }} />
          ) : (
            <span
              key={`f${ms}`}
              className={[
                styles.mark,
                loop ? "" : styles.markOneShot,
                lane.paused ? styles.markPaused : "",
              ].join(" ")}
              style={{ left: pct(ms) }}
            />
          ),
        )}
      </div>
      {selected && (
        <FireCard
          task={task}
          atMs={lane.fires.find((ms) => ms >= now) ?? null}
          now={now}
          ctx={ctx}
          className={styles.dayCard}
          style={{ top: 40 }}
          onClose={() => onSelect(null)}
        />
      )}
    </div>
  );
}
