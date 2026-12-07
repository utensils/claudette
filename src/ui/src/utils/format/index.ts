/** Shared display formatters for costs, counts and elapsed time. One rule
 *  per kind of number so the same figure reads the same everywhere. */

/** Real minus sign for churn and other negative figures. */
export const MINUS = "−";

/** Round to one decimal, dropping the decimal once rounding reaches 10. */
function compact(value: number, suffix: string): string {
  const tenths = Math.round(value * 10) / 10;
  return tenths >= 10 ? `${Math.round(value)}${suffix}` : `${tenths.toFixed(1)}${suffix}`;
}

/** Counts and token totals: 412, 1.2k, 12k, 1.2M, 12M. Rounds, never truncates. */
export function formatCount(n: number): string {
  if (!Number.isFinite(n)) return "0";
  const abs = Math.abs(n);
  if (abs < 999.5) return String(Math.round(n));
  // 999.5k and up rounds into the million range.
  if (abs < 999_500) return compact(n / 1000, "k");
  return compact(n / 1_000_000, "M");
}

/** Costs: $0.00, <$0.01, $1.23, $1.2k. */
export function formatCost(usd: number): string {
  if (!Number.isFinite(usd) || usd <= 0) return "$0.00";
  if (usd < 0.01) return "<$0.01";
  const rounded = Math.round(usd * 100) / 100;
  if (rounded < 1000) return `$${rounded.toFixed(2)}`;
  return `$${(usd / 1000).toFixed(1)}k`;
}

/** Compact elapsed time for rows and cards: 45s, 12m, 1h 5m. */
export function formatElapsedCompact(seconds: number): string {
  const secs = Math.max(0, Math.floor(Number.isFinite(seconds) ? seconds : 0));
  if (secs < 60) return `${secs}s`;
  const minutes = Math.floor(secs / 60);
  if (minutes < 60) return `${minutes}m`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}

/** Churn figures: "+12" for added lines, "−" (real minus) plus the count
 *  for removed. Zero carries no sign: "0". */
export function formatChurn(n: number, kind: "added" | "removed"): string {
  if (!Number.isFinite(n) || Math.round(n) === 0) return "0";
  return `${kind === "added" ? "+" : MINUS}${formatCount(n)}`;
}
