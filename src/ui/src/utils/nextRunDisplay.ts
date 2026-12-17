import type { TFunction } from "i18next";
import type { ScheduledTask } from "../services/tauri";
import type { UpcomingTask } from "./workspaceNextTasks";

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const WEEK = 7 * DAY;

/** What a "next run" time reads as, before it is turned into words. */
export type NextRunTime =
  | { kind: "due" }
  /** Under 24 hours away: a countdown such as "2h 14m". */
  | { kind: "relative"; countdown: string }
  /** Weekday and time within a week, a date beyond: already localized. */
  | { kind: "absolute"; text: string };

function startOfDay(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/** Whole calendar days from `now` to `ms`, in local time. */
function dayOffset(ms: number, now: number): number {
  return Math.round((startOfDay(ms) - startOfDay(now)) / DAY);
}

function clock(ms: number, lang: string): string {
  return new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit" }).format(ms);
}

function weekdayClock(ms: number, lang: string): string {
  return new Intl.DateTimeFormat(lang, {
    weekday: "short",
    hour: "numeric",
    minute: "2-digit",
  }).format(ms);
}

/** A time for a row's narrow right edge: "11:56p", "9:00a" where the locale
 *  writes AM/PM (the period shrinks to its first letter, no space), and
 *  unchanged "11:56" where it uses 24 hours. The hover card and the spoken
 *  label carry the full form. */
function compactClock(ms: number, lang: string): string {
  const parts = new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit" }).formatToParts(ms);
  return parts
    .map((part) =>
      part.type === "dayPeriod" && /^[ap]\.?m\.?$/i.test(part.value.trim())
        ? part.value.trim().charAt(0).toLowerCase()
        : part.value,
    )
    .join("")
    .replace(/[\s\u202f\u00a0]+/g, "");
}

/** Weekday and time for a row: "Mon 11:56AM", "Mo 11:56". */
function weekdayCompactClock(ms: number, lang: string): string {
  const day = new Intl.DateTimeFormat(lang, { weekday: "short" })
    .format(ms)
    .replace(/\.$/, "");
  return `${day} ${compactClock(ms, lang)}`;
}

function dateOnly(ms: number, lang: string): string {
  return new Intl.DateTimeFormat(lang, { day: "numeric", month: "short" }).format(ms);
}

/** "2h 14m", "45m", "<1m": minute resolution, for fires under 24 hours away. */
export function formatUntil(deltaMs: number): string {
  const minutes = Math.floor(deltaMs / MINUTE);
  if (minutes < 1) return "<1m";
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  if (h === 0) return `${m}m`;
  return m === 0 ? `${h}h` : `${h}h ${m}m`;
}

/**
 * The sidebar row's "next run": a countdown under 24 hours, weekday and time
 * within a week, otherwise a date.
 */
export function formatNextRun(
  atMs: number,
  now: number,
  lang: string,
  opts: { compact?: boolean } = {},
): NextRunTime {
  const delta = atMs - now;
  if (delta <= 0) return { kind: "due" };
  if (delta < DAY) return { kind: "relative", countdown: formatUntil(delta) };
  if (opts.compact) {
    // The row's right edge is narrow: a weekday and time within a week, a bare
    // date beyond (the hover card carries the time).
    return {
      kind: "absolute",
      text: delta < WEEK ? weekdayCompactClock(atMs, lang) : dateOnly(atMs, lang),
    };
  }
  if (delta < WEEK) return { kind: "absolute", text: weekdayClock(atMs, lang) };
  return { kind: "absolute", text: `${dateOnly(atMs, lang)} ${clock(atMs, lang)}` };
}

/**
 * The time a sleeping workspace wakes ("Sun 06:00"). Always a clock time, never
 * a countdown: the same day reads as the time alone, within a week as weekday
 * and time, beyond that as a date and time. `compact` is the row's form: the
 * period tucked in ("6:00AM"), and a bare date beyond a week.
 */
export function formatWakesAt(
  atMs: number,
  now: number,
  lang: string,
  opts: { compact?: boolean } = {},
): string {
  const offset = dayOffset(atMs, now);
  if (opts.compact) {
    if (offset <= 0) return compactClock(atMs, lang);
    if (atMs - now < WEEK) return weekdayCompactClock(atMs, lang);
    return dateOnly(atMs, lang);
  }
  if (offset <= 0) return clock(atMs, lang);
  if (atMs - now < WEEK) return weekdayClock(atMs, lang);
  return `${dateOnly(atMs, lang)} ${clock(atMs, lang)}`;
}

function capitalize(text: string, lang: string): string {
  return text ? text.charAt(0).toLocaleUpperCase(lang) + text.slice(1) : text;
}

/**
 * A day-and-time for menus and cards: "Today 09:00", "Tomorrow 09:00", then
 * weekday and time within a week, then date and time. `omitToday` drops the
 * day word for fires today ("09:00").
 */
export function formatRunWhen(
  atMs: number,
  now: number,
  lang: string,
  opts: { omitToday?: boolean } = {},
): string {
  const offset = dayOffset(atMs, now);
  const time = clock(atMs, lang);
  if (offset <= 0) {
    if (opts.omitToday) return time;
    return `${capitalize(new Intl.RelativeTimeFormat(lang, { numeric: "auto" }).format(0, "day"), lang)} ${time}`;
  }
  if (offset === 1) {
    return `${capitalize(new Intl.RelativeTimeFormat(lang, { numeric: "auto" }).format(1, "day"), lang)} ${time}`;
  }
  if (atMs - now < WEEK) return weekdayClock(atMs, lang);
  return `${dateOnly(atMs, lang)} ${time}`;
}

/** A `NextRunTime` as the words a row or card shows ("in 2h 14m", "Fri 10:00"). */
export function nextRunTimeText(time: NextRunTime, t: TFunction<"sidebar">): string {
  switch (time.kind) {
    case "due":
      return t("next_run_due");
    case "relative":
      return t("next_run_in", { time: time.countdown });
    case "absolute":
      return time.text;
  }
}

/** A task's schedule in words: its human schedule, else the cron expression,
 *  else "Once" for a one-shot. */
export function scheduleSummary(task: ScheduledTask, once: string): string {
  return task.human_schedule || task.cron_expr || once;
}

/** What a task is called: its name, else its prompt's first line. */
export function upcomingTaskTitle(task: ScheduledTask): string {
  return task.name || (task.prompt ?? "").split("\n")[0];
}

/**
 * The hover card for a workspace row that shows a next run: a title line, the
 * task, its schedule with how many more tasks fire here, and the PR line that
 * moved off the row. Plain lines (the app tooltip keeps the breaks).
 */
export function buildNextRunCard(args: {
  t: TFunction<"sidebar">;
  lang: string;
  now: number;
  sleeping: boolean;
  upcoming: readonly UpcomingTask[];
  prLine?: string | null;
}): string {
  const { t, lang, now, sleeping, upcoming, prLine } = args;
  const first = upcoming[0];
  if (!first) return "";
  const title = sleeping
    ? t("next_run_card_sleeping", { when: formatWakesAt(first.atMs, now, lang) })
    : t("next_run_card_waiting", {
        when: nextRunTimeText(formatNextRun(first.atMs, now, lang), t),
      });
  const more = upcoming.length - 1;
  const schedule = scheduleSummary(first.task, t("next_run_one_time"));
  const lines = [
    title,
    upcomingTaskTitle(first.task),
    more > 0 ? `${schedule} · ${t("next_run_more_tasks", { count: more })}` : schedule,
  ];
  if (prLine) lines.push(prLine);
  return lines.join("\n");
}

/** What the workspace context menu needs about the next run. */
export interface NextRunMenuInfo {
  taskId: string;
  taskTitle: string;
  /** "09:00", or a day and time when not today: "Wakes at …". */
  wakesWhen: string;
  /** "Today 09:00": the "Next run · …" item. */
  nextWhen: string;
}

export function nextRunMenuInfo(
  upcoming: readonly UpcomingTask[],
  now: number,
  lang: string,
): NextRunMenuInfo | null {
  const first = upcoming[0];
  if (!first) return null;
  return {
    taskId: first.task.id,
    taskTitle: upcomingTaskTitle(first.task),
    wakesWhen: formatRunWhen(first.atMs, now, lang, { omitToday: true }),
    nextWhen: formatRunWhen(first.atMs, now, lang),
  };
}
