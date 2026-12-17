import { describe, expect, it } from "vitest";
import type { TFunction } from "i18next";
import type { ScheduledTask } from "../services/tauri";
import {
  buildNextRunCard,
  formatNextRun,
  formatRunWhen,
  formatUntil,
  formatWakesAt,
  nextRunMenuInfo,
  nextRunTimeText,
  scheduleSummary,
} from "./nextRunDisplay";

// Local-time instants so the day maths match the formatter's.
const NOW = new Date(2026, 11, 16, 7, 0, 0).getTime(); // Wed 16 Dec, 07:00
const at = (day: number, h: number, m = 0) => new Date(2026, 11, day, h, m, 0).getTime();

const t = ((key: string, opts?: Record<string, unknown>) =>
  opts ? `${key}:${JSON.stringify(opts)}` : key) as unknown as TFunction<"sidebar">;

function task(over: Partial<ScheduledTask> = {}): ScheduledTask {
  return {
    id: "t1",
    name: "Triage new issues",
    prompt: "triage",
    human_schedule: "Weekdays at 09:00",
    cron_expr: "0 9 * * 1-5",
    ...over,
  } as ScheduledTask;
}

describe("formatNextRun", () => {
  it("is a countdown under 24 hours", () => {
    expect(formatNextRun(at(16, 9, 14), NOW, "en")).toEqual({ kind: "relative", countdown: "2h 14m" });
    expect(formatNextRun(NOW + 30 * 60_000, NOW, "en")).toEqual({ kind: "relative", countdown: "30m" });
    expect(formatNextRun(NOW + 20_000, NOW, "en")).toEqual({ kind: "relative", countdown: "<1m" });
    expect(formatNextRun(NOW + 23 * 3_600_000, NOW, "en")).toEqual({ kind: "relative", countdown: "23h" });
  });

  it("is weekday and time within a week", () => {
    const r = formatNextRun(at(18, 10), NOW, "en");
    expect(r.kind).toBe("absolute");
    expect(r.kind === "absolute" && r.text).toMatch(/^Fri/);
    expect(r.kind === "absolute" && r.text).toMatch(/10:00/);
  });

  it("is a date beyond a week", () => {
    const r = formatNextRun(at(30, 10), NOW, "en");
    expect(r.kind).toBe("absolute");
    expect(r.kind === "absolute" && r.text).toMatch(/Dec/);
    expect(r.kind === "absolute" && r.text).not.toMatch(/10:00/);
  });

  it("is due when the time has passed", () => {
    expect(formatNextRun(NOW - 1000, NOW, "en")).toEqual({ kind: "due" });
  });

  it("turns into the words the row shows", () => {
    expect(nextRunTimeText({ kind: "relative", countdown: "2h 14m" }, t)).toBe(
      'next_run_in:{"time":"2h 14m"}',
    );
    expect(nextRunTimeText({ kind: "absolute", text: "Fri 10:00" }, t)).toBe("Fri 10:00");
    expect(nextRunTimeText({ kind: "due" }, t)).toBe("next_run_due");
  });
});

describe("formatUntil", () => {
  it("rounds down to the minute", () => {
    expect(formatUntil(59_999)).toBe("<1m");
    expect(formatUntil(60_000)).toBe("1m");
    expect(formatUntil(2 * 3_600_000 + 14 * 60_000 + 59_000)).toBe("2h 14m");
    expect(formatUntil(3 * 3_600_000)).toBe("3h");
  });
});

describe("formatWakesAt", () => {
  it("is the time alone today, weekday and time within a week, date and time beyond", () => {
    expect(formatWakesAt(at(16, 9), NOW, "en")).toMatch(/^9:00/);
    expect(formatWakesAt(at(20, 6), NOW, "en")).toMatch(/^Sun.*6:00/);
    const far = formatWakesAt(at(30, 6), NOW, "en");
    expect(far).toMatch(/Dec/);
    expect(far).toMatch(/6:00/);
  });
});

describe("formatRunWhen", () => {
  it("names today and tomorrow, then falls back to the weekday", () => {
    expect(formatRunWhen(at(16, 9), NOW, "en")).toMatch(/^Today 9:00/);
    expect(formatRunWhen(at(17, 9), NOW, "en")).toMatch(/^Tomorrow 9:00/);
    expect(formatRunWhen(at(19, 9), NOW, "en")).toMatch(/^Sat/);
  });

  it("drops the day word for today when asked", () => {
    expect(formatRunWhen(at(16, 9), NOW, "en", { omitToday: true })).toMatch(/^9:00/);
    expect(formatRunWhen(at(17, 9), NOW, "en", { omitToday: true })).toMatch(/^Tomorrow/);
  });

  it("uses the UI language's own words", () => {
    expect(formatRunWhen(at(16, 9), NOW, "de")).toMatch(/^Heute/);
    expect(formatRunWhen(at(16, 9), NOW, "fr")).toMatch(/^Aujourd/);
  });
});

describe("buildNextRunCard", () => {
  const upcoming = [
    { task: task(), atMs: at(16, 9, 14) },
    { task: task({ id: "t2", name: "Other" }), atMs: at(17, 9) },
  ];

  it("lists title, task, schedule with the others, then the PR line", () => {
    const lines = buildNextRunCard({
      t,
      lang: "en",
      now: NOW,
      sleeping: false,
      upcoming,
      prLine: "PR: open #12",
    }).split("\n");
    expect(lines[0]).toContain("next_run_card_waiting");
    expect(lines[0]).toContain("next_run_in");
    expect(lines[1]).toBe("Triage new issues");
    expect(lines[2]).toBe('Weekdays at 09:00 · next_run_more_tasks:{"count":1}');
    expect(lines[3]).toBe("PR: open #12");
  });

  it("says when a sleeping workspace wakes, and omits absent parts", () => {
    const lines = buildNextRunCard({
      t,
      lang: "en",
      now: NOW,
      sleeping: true,
      upcoming: upcoming.slice(0, 1),
    }).split("\n");
    expect(lines[0]).toContain("next_run_card_sleeping");
    expect(lines[2]).toBe("Weekdays at 09:00");
    expect(lines).toHaveLength(3);
  });

  it("is empty without a task", () => {
    expect(buildNextRunCard({ t, lang: "en", now: NOW, sleeping: false, upcoming: [] })).toBe("");
  });
});

describe("scheduleSummary and nextRunMenuInfo", () => {
  it("falls back from the human schedule to cron to Once", () => {
    expect(scheduleSummary(task(), "Once")).toBe("Weekdays at 09:00");
    expect(scheduleSummary(task({ human_schedule: null }), "Once")).toBe("0 9 * * 1-5");
    expect(scheduleSummary(task({ human_schedule: null, cron_expr: null }), "Once")).toBe("Once");
  });

  it("builds the menu strings from the soonest task", () => {
    const info = nextRunMenuInfo([{ task: task(), atMs: at(16, 9) }], NOW, "en");
    expect(info).toMatchObject({ taskId: "t1", taskTitle: "Triage new issues" });
    expect(info?.wakesWhen).toMatch(/^9:00/);
    expect(info?.nextWhen).toMatch(/^Today 9:00/);
    expect(nextRunMenuInfo([], NOW, "en")).toBeNull();
  });
});
