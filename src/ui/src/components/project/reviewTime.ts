/** "4m", "2h": how long a review has been running. */
export function formatRunning(
  sinceMs: number,
  nowMs: number,
  minutes: (n: number | string) => string,
  hours: (n: number) => string,
): string {
  const elapsed = Math.floor(Math.max(0, nowMs - sinceMs) / 60_000);
  if (elapsed < 1) return minutes("<1");
  return elapsed < 60 ? minutes(elapsed) : hours(Math.floor(elapsed / 60));
}

/** A past day: "today", "yesterday" and "3 days ago" within a week, else the
 *  date ("Dec 18"). Which of the two it is picks the sentence around it. */
export function formatDay(
  atMs: number,
  nowMs: number,
  locale: string,
): { relative: boolean; text: string } {
  const dayStart = (ms: number) => new Date(ms).setHours(0, 0, 0, 0);
  // Rounded, so a 23 or 25 hour day still counts as one.
  const days = Math.max(0, Math.round((dayStart(nowMs) - dayStart(atMs)) / 86_400_000));
  if (days < 7) {
    const format = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
    // `0 - days`: -0 would read as the past in some locales.
    return { relative: true, text: format.format(0 - days, "day") };
  }
  const sameYear = new Date(atMs).getFullYear() === new Date(nowMs).getFullYear();
  const format = new Intl.DateTimeFormat(locale, {
    month: "short",
    day: "numeric",
    ...(!sameYear && { year: "numeric" }),
  });
  return { relative: false, text: format.format(atMs) };
}
