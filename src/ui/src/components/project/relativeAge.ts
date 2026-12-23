import { formatTimeAgo } from "./timeAgo";

/** `formatTimeAgo`, but counting seconds under a minute, where its "now"
 *  would read as "now ago". Empty for a missing or unreadable time. */
export function formatAge(iso: string, seconds: (n: number) => string): string {
  const elapsed = (Date.now() - Date.parse(iso)) / 1000;
  if (Number.isNaN(elapsed)) return "";
  return elapsed < 60 ? seconds(Math.max(0, Math.floor(elapsed))) : formatTimeAgo(iso);
}
