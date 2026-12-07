import { useEffect, useRef, useState } from "react";
import { type ScheduleCalendar, listScheduledCalendar } from "../../services/tauri";

/**
 * Projected fires and recorded runs for `[from, to)`. Re-reads when the
 * range moves or `refreshKey` changes (pass the store's task and run lists,
 * which change on every `scheduled-tasks-changed`). Keeps the last good
 * calendar on error so the grid doesn't blank on a transient failure.
 * Fetches nothing while `enabled` is false (the List view).
 */
export function useScheduleCalendar(
  from: Date,
  to: Date,
  refreshKey: unknown,
  enabled = true,
) {
  const [calendar, setCalendar] = useState<ScheduleCalendar | null>(null);
  const [error, setError] = useState<string | null>(null);
  const seq = useRef(0);
  const fromMs = from.getTime();
  const toMs = to.getTime();

  useEffect(() => {
    if (!enabled) return;
    const mine = ++seq.current;
    listScheduledCalendar(new Date(fromMs).toISOString(), new Date(toMs).toISOString())
      .then((cal) => {
        if (mine !== seq.current) return;
        setCalendar(cal);
        setError(null);
      })
      .catch((e: unknown) => {
        if (mine !== seq.current) return;
        setError(String(e));
      });
  }, [fromMs, toMs, refreshKey, enabled]);

  // A calendar for another range is stale: hide it rather than draw it on
  // the wrong days.
  const current =
    calendar &&
    Date.parse(calendar.from) === fromMs &&
    Date.parse(calendar.to) === toMs
      ? calendar
      : null;
  return { calendar: current, error };
}

/** Width of an element, tracked with a ResizeObserver. 0 until measured. */
export function useElementWidth<T extends HTMLElement>() {
  const ref = useRef<T>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver((entries) => {
      const w = Math.round(entries[0]?.contentRect.width ?? 0);
      setWidth((prev) => (prev === w ? prev : w));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  return { ref, width };
}

/** `Date.now()`, updated at the top of every minute. The calendar only
 *  needs minute precision; a 1s tick would re-render every chip. */
export function useMinuteNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    let id: number;
    const schedule = () => {
      id = window.setTimeout(() => {
        setNow(Date.now());
        schedule();
      }, 60_000 - (Date.now() % 60_000) + 50);
    };
    schedule();
    return () => window.clearTimeout(id);
  }, []);
  return now;
}
