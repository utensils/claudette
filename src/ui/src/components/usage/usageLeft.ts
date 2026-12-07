import type { UsageBucket } from "../../types/usage";

/** How worried the reader should be about a window, by what is left.
 *  The thresholds are the composer meter's (warn at 60% used, stop at
 *  85% used; see `usageBandColor`), expressed as what remains. */
export type UsageLeftBand = "ok" | "warn" | "stop";

/** A reading older than this is shown as out of date. */
export const USAGE_STALE_MS = 60 * 60 * 1000;

/** Whole percent of a bounded bucket still available, 0..100. */
export function percentLeft(bucket: UsageBucket): number {
  const used = Math.min(Math.max(bucket.utilization, 0), 1);
  return Math.max(0, Math.round((1 - used) * 100));
}

export function usageLeftBand(pctLeft: number): UsageLeftBand {
  if (pctLeft <= 15) return "stop";
  if (pctLeft <= 40) return "warn";
  return "ok";
}

/** The bounded window with the least left: the one the user hits first.
 *  Ties keep the provider's order. `null` when nothing is bounded. */
export function tightestBucket(buckets: readonly UsageBucket[]): UsageBucket | null {
  let best: UsageBucket | null = null;
  for (const b of buckets) {
    if (!b.is_bounded) continue;
    if (!best || b.utilization > best.utilization) best = b;
  }
  return best;
}

export function isUsageStale(fetchedAtMs: number, now: number = Date.now()): boolean {
  return fetchedAtMs > 0 && now - fetchedAtMs > USAGE_STALE_MS;
}

/** The oldest of several reading times (ms), ignoring unset ones; `null`
 *  when there are none. The collapsed strip shows one age for all. */
export function oldestReadingMs(fetchedAtMs: readonly number[]): number | null {
  const set = fetchedAtMs.filter((ms) => ms > 0);
  return set.length === 0 ? null : Math.min(...set);
}

export type ReadingAge =
  | { unit: "now" }
  | { unit: "minutes" | "hours" | "days"; n: number };

/** How long ago a reading was taken, coarsened for a compact label. */
export function readingAge(fetchedAtMs: number, now: number = Date.now()): ReadingAge {
  const sec = Math.max(0, Math.floor((now - fetchedAtMs) / 1000));
  if (sec < 60) return { unit: "now" };
  const min = Math.floor(sec / 60);
  if (min < 60) return { unit: "minutes", n: min };
  const hr = Math.floor(min / 60);
  if (hr < 24) return { unit: "hours", n: hr };
  return { unit: "days", n: Math.floor(hr / 24) };
}

/** One provider's tightest window, for the sidebar footer meter. */
export interface TightestReading<P extends string = string> {
  provider: P;
  label: string;
  pctLeft: number;
}

/**
 * The tightest window per provider, in display order, from readings
 * already in the store. Providers with no bounded reading yet are left
 * out: the footer never reads on its own.
 */
export function tightestReadings<P extends string>(
  providers: readonly P[],
  bucketsByProvider: Readonly<Partial<Record<P, readonly UsageBucket[]>>>,
): TightestReading<P>[] {
  return providers.flatMap((provider) => {
    const head = tightestBucket(bucketsByProvider[provider] ?? []);
    return head ? [{ provider, label: head.label, pctLeft: percentLeft(head) }] : [];
  });
}
