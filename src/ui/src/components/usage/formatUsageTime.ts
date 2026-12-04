/** Local wall-clock time (e.g. "09:41") for a "last updated" line. */
export function formatUsageTime(ms: number): string {
  return new Date(ms).toLocaleTimeString(undefined, {
    hour: "2-digit",
    minute: "2-digit",
  });
}
