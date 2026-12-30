import { useEffect, useState } from "react";
import type { TFunction } from "i18next";

/** The current time, re-read every `everyMs` so "2m" and "last updated" stay honest. */
export function useNow(everyMs = 30_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(timer);
  }, [everyMs]);
  return now;
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** "now", "2m", "3h", "1d": the compact age on rows and cards. */
export function shortAgo(t: TFunction<"shell">, since: number | null, now: number): string {
  if (since === null) return "";
  const elapsed = Math.max(0, now - since);
  if (elapsed < MINUTE) return t("short_now");
  if (elapsed < HOUR) return t("short_minutes", { count: Math.floor(elapsed / MINUTE) });
  if (elapsed < DAY) return t("short_hours", { count: Math.floor(elapsed / HOUR) });
  return t("short_days", { count: Math.floor(elapsed / DAY) });
}

/** "just now", "3 min ago", "2 h ago", "1 d ago": prose for "last updated" and "last seen". */
export function longAgo(t: TFunction<"shell">, since: number, now: number): string {
  const elapsed = Math.max(0, now - since);
  if (elapsed < MINUTE) return t("ago_now");
  if (elapsed < HOUR) return t("ago_minutes", { count: Math.floor(elapsed / MINUTE) });
  if (elapsed < DAY) return t("ago_hours", { count: Math.floor(elapsed / HOUR) });
  return t("ago_days", { count: Math.floor(elapsed / DAY) });
}
