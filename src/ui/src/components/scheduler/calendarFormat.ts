import type { TFunction } from "i18next";
import type { ScheduledTask } from "../../services/tauri";
import type { TaskStatus } from "./schedulerModel";

/** "09:00" or "9:00 AM", in the UI language's clock. */
export function formatTime(ms: number, lang: string): string {
  return new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit" }).format(ms);
}

/** "Mon" */
export function formatWeekday(day: Date, lang: string): string {
  return new Intl.DateTimeFormat(lang, { weekday: "short" }).format(day);
}

/** "Mon 7 Dec" */
export function formatDay(day: Date | number, lang: string): string {
  return new Intl.DateTimeFormat(lang, { weekday: "short", day: "numeric", month: "short" }).format(day);
}

/** "Mon 7 Dec, 09:00" */
export function formatDayTime(ms: number, lang: string): string {
  return new Intl.DateTimeFormat(lang, {
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
  }).format(ms);
}

/** "7 – 13 Dec" for a range of local days (end inclusive). */
export function formatRange(first: Date, last: Date, lang: string): string {
  const fmt = new Intl.DateTimeFormat(lang, { day: "numeric", month: "short" });
  return first.getTime() === last.getTime() ? formatDay(first, lang) : fmt.formatRange(first, last);
}

/** What the page shows for a task: its name, else its prompt's first line. */
export function taskTitle(task: ScheduledTask): string {
  return task.name || task.prompt.split("\n")[0];
}

/** Everything a calendar view needs to describe and act on a task. One
 *  memoized object, so the views can skip re-rendering on the page's 1s
 *  countdown tick. */
export interface TaskContext {
  byId: ReadonlyMap<string, ScheduledTask>;
  statusOf: (task: ScheduledTask) => TaskStatus;
  workspaceLabel: (task: ScheduledTask) => string;
  targetLabel: (task: ScheduledTask) => string;
  backendLabel: (task: ScheduledTask) => string | null;
  sessionName: (workspaceId: string, sessionId: string) => string;
  /** Ids of sleeping workspaces: a fire aimed at one wakes it to run. */
  asleepWorkspaceIds: ReadonlySet<string>;
  busyId: string | null;
  onOpenSession: (workspaceId: string, sessionId: string) => void;
  onRun: (task: ScheduledTask) => void;
  onEdit: (task: ScheduledTask) => void;
  onPause: (task: ScheduledTask) => void;
  onResume: (task: ScheduledTask) => void;
  onDelete: (task: ScheduledTask) => void;
  t: TFunction<"scheduler">;
  lang: string;
}
