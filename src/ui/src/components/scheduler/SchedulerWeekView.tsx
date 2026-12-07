import { type KeyboardEvent, memo } from "react";
import { AgentStatus, Icon } from "../ui";
import { type PlacedItem, type WeekLayout, bandDays, minuteOfDay, startOfDay } from "./calendarModel";
import { type TaskContext, formatTime, formatWeekday, taskTitle } from "./calendarFormat";
import { FireCard } from "./FireCard";
import styles from "./SchedulerCalendar.module.css";

/** Pixels per hour on the grid; matches `--hour` in the CSS. */
const HOUR_PX = 22;
const GRID_PX = HOUR_PX * 24;
/** Rough card height, to keep it inside the grid near the bottom. */
const CARD_PX = 260;

export interface SchedulerWeekViewProps {
  layout: WeekLayout;
  /** Minute-precision now. */
  now: number;
  ctx: TaskContext;
  selectedKey: string | null;
  onSelect: (key: string | null) => void;
  /** The range starts before today, where history is thin. */
  showsPast: boolean;
}

const CHIP_STATE_CLASS = {
  upcoming: "",
  paused: styles.chipPaused,
  ok: styles.chipOk,
  failed: styles.chipFailed,
} as const;

/** Seven (or three) days of fires: a repeating lane for busy loops, then
 *  24 hours of chips. Arrow keys move between chips in time order. */
export const SchedulerWeekView = memo(function SchedulerWeekView({
  layout,
  now,
  ctx,
  selectedKey,
  onSelect,
  showsPast,
}: SchedulerWeekViewProps) {
  const { t, lang } = ctx;
  const today = startOfDay(now).getTime();
  const n = layout.days.length;

  const onGridKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight"].includes(e.key)) return;
    const chips = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>("[data-chip]"));
    // Time order across days is DOM order: columns left to right, chips
    // sorted within each.
    const i = chips.indexOf(document.activeElement as HTMLButtonElement);
    if (i < 0) return;
    const next = e.key === "ArrowDown" || e.key === "ArrowRight" ? i + 1 : i - 1;
    if (next < 0 || next >= chips.length) return;
    e.preventDefault();
    chips[next].focus();
  };

  return (
    <div className={styles.week} role="region" aria-label={t("view_week")}>
      <div className={styles.weekHead}>
        <div className={styles.gutter} />
        {layout.days.map((day) => {
          const isToday = day.getTime() === today;
          return (
            <div key={day.getTime()} className={`${styles.dayHead} ${isToday ? styles.dayHeadToday : ""}`}>
              <span>{formatWeekday(day, lang)}</span>
              <span className={styles.dayNum}>{day.getDate()}</span>
              {isToday && <span className={styles.todayBadge}>{t("today_badge")}</span>}
            </div>
          );
        })}
      </div>

      {layout.bands.length > 0 && (
        <div className={styles.lane}>
          <div className={`${styles.gutter} ${styles.laneIcon}`} title={t("repeating_lane")}>
            <Icon name="repeat" size={14} label={t("repeating_lane")} />
          </div>
          <div className={styles.bands}>
            {layout.bands.map((band) => {
              const task = ctx.byId.get(band.taskId);
              if (!task) return null;
              const covered = bandDays(band);
              const first = covered.indexOf(true);
              const last = covered.lastIndexOf(true);
              const key = `band:${band.taskId}`;
              const selected = selectedKey === key;
              const perDay = band.perDay[first];
              const cadence = task.human_schedule ?? task.cron_expr ?? "";
              const meta = [cadence, band.truncated ? null : t("band_per_day", { count: perDay })]
                .filter(Boolean)
                .join(" · ");
              return (
                <div key={key} style={{ position: "relative" }}>
                  <button
                    type="button"
                    className={`${styles.band} ${band.running ? styles.bandRunning : ""} ${
                      band.paused ? styles.bandPaused : ""
                    } ${selected ? styles.bandSelected : ""}`}
                    style={{ width: "100%" }}
                    aria-label={`${taskTitle(task)}, ${meta}`}
                    aria-expanded={selected}
                    onClick={(e) => {
                      e.currentTarget.focus();
                      onSelect(selected ? null : key);
                    }}
                  >
                    {covered.map((on, i) =>
                      on ? (
                        <span
                          key={i}
                          className={`${styles.bandSeg} ${i === first ? styles.bandFirst : ""} ${
                            i === last ? styles.bandLast : ""
                          }`}
                        />
                      ) : (
                        <span key={i} className={styles.bandGap} />
                      ),
                    )}
                    <span className={styles.bandLabel} style={{ left: `calc(100% / ${n} * ${first} + 8px)` }}>
                      {band.running ? (
                        <AgentStatus state="running" decorative />
                      ) : (
                        <Icon name="repeat" size={12} />
                      )}
                      <span className={styles.bandName}>{taskTitle(task)}</span>
                      <span className={styles.bandMeta}>{meta}</span>
                    </span>
                  </button>
                  {selected && (
                    <FireCard
                      task={task}
                      atMs={null}
                      now={now}
                      ctx={ctx}
                      style={{ top: 26, left: `min(calc(100% / ${n} * ${first}), calc(100% - 320px))` }}
                      onClose={() => onSelect(null)}
                    />
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}

      <div className={styles.weekBody}>
        <div className={`${styles.gutter} ${styles.hours}`} aria-hidden="true">
          {Array.from({ length: 8 }, (_, i) => i * 3).map((h) => (
            <div key={h} className={styles.hourLabel} style={{ top: h * HOUR_PX }}>
              {String(h).padStart(2, "0")}
            </div>
          ))}
        </div>
        <div className={styles.grid} onKeyDown={onGridKeyDown}>
          {Array.from({ length: 23 }, (_, i) => i + 1).map((h) => (
            <div
              key={h}
              className={`${styles.hourLine} ${h % 3 === 0 ? styles.hourLineMajor : ""}`}
              style={{ top: h * HOUR_PX }}
            />
          ))}
          {layout.days.map((day, col) => {
            const isToday = day.getTime() === today;
            const nowTop = (minuteOfDay(now) / 60) * HOUR_PX;
            return (
              <div key={day.getTime()} className={`${styles.col} ${isToday ? styles.colToday : ""}`}>
                {layout.items[col].map((item) => (
                  <Chip
                    key={item.key}
                    item={item}
                    ctx={ctx}
                    selected={selectedKey === item.key}
                    onSelect={onSelect}
                  />
                ))}
                {isToday && (
                  <div className={styles.nowLine} style={{ top: nowTop }}>
                    <span className={styles.nowLabel}>{formatTime(now, lang)}</span>
                  </div>
                )}
                {layout.items[col].map((item) => {
                  if (selectedKey !== item.key) return null;
                  const task = ctx.byId.get(item.taskId);
                  if (!task) return null;
                  const top = Math.min((minuteOfDay(item.atMs) / 60) * HOUR_PX - 6, GRID_PX - CARD_PX);
                  // Open toward the side with room: right of the first
                  // columns, left of the last two.
                  const side = col >= n - 2 ? { right: "calc(100% + 6px)" } : { left: "calc(100% + 6px)" };
                  return (
                    <FireCard
                      key={`card:${item.key}`}
                      task={task}
                      atMs={item.atMs}
                      result={item.state === "ok" || item.state === "failed" ? item.state : undefined}
                      now={now}
                      ctx={ctx}
                      style={{ top: Math.max(0, top), ...side }}
                      onClose={() => onSelect(null)}
                    />
                  );
                })}
              </div>
            );
          })}
        </div>
      </div>
      {showsPast && <p className={styles.footNote}>{t("history_note")}</p>}
    </div>
  );
});

function Chip({
  item,
  ctx,
  selected,
  onSelect,
}: {
  item: PlacedItem;
  ctx: TaskContext;
  selected: boolean;
  onSelect: (key: string | null) => void;
}) {
  const task = ctx.byId.get(item.taskId);
  if (!task) return null;
  const { t, lang } = ctx;
  const status = ctx.statusOf(task);
  const failing = item.state === "upcoming" && (status === "failing" || status === "disabled");
  const top = (minuteOfDay(item.atMs) / 60) * HOUR_PX;
  const width = 100 / item.lanes;
  const time = formatTime(item.atMs, lang);
  const label = `${time} ${taskTitle(task)}, ${t(`fire_${item.state}`)}`;
  return (
    <button
      type="button"
      data-chip
      className={[
        styles.chip,
        item.oneShot ? styles.chipOneShot : "",
        CHIP_STATE_CLASS[item.state],
        failing ? styles.chipFailing : "",
        selected ? styles.chipSelected : "",
      ].join(" ")}
      style={{
        top,
        left: `calc(${item.lane * width}% + 3px)`,
        width: `calc(${width}% - 6px)`,
      }}
      title={label}
      aria-label={label}
      aria-expanded={selected}
      onClick={(e) => {
        e.currentTarget.focus();
        onSelect(selected ? null : item.key);
      }}
    >
      <span className={styles.chipName}>{taskTitle(task)}</span>
      {item.state === "ok" && (
        <span className={styles.chipMark}>
          <Icon name="check" size={12} />
        </span>
      )}
      {item.state === "failed" && (
        <span className={styles.chipMark}>
          <Icon name="close" size={12} />
        </span>
      )}
    </button>
  );
}
