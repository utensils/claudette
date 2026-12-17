// Pure helpers for the Sleep section. Bounds mirror `src/sleep_settings.rs`;
// the registry test pins the defaults.

export const MIN_IDLE_MINUTES = 1;
export const MAX_IDLE_MINUTES = 24 * 60;
export const MAX_WAKE_EARLY_MINUTES = 5;

const IDLE_PRESETS = [5, 10, 15, 30, 60, 120, 240, 480, 1440] as const;
const WAKE_EARLY_PRESETS = [0, 1, 2, 3, 4, 5] as const;

/** Stored boolean: only the literal "true" is on; a missing value uses the default. */
export function parseStoredBool(raw: string | null | undefined, fallback: boolean): boolean {
  if (raw === "true") return true;
  if (raw === "false") return false;
  return fallback;
}

const I64_MIN = -(2n ** 63n);
const I64_MAX = 2n ** 63n - 1n;

/**
 * Stored minutes, read like `parse_minutes` in `src/sleep_settings.rs`: an
 * optionally signed integer that fits an i64 is clamped to the range; anything
 * else (missing, unreadable, too long) is the default.
 */
export function parseStoredMinutes(
  raw: string | null | undefined,
  fallback: number,
  min: number,
  max: number,
): number {
  const trimmed = raw?.trim();
  if (!trimmed || !/^[+-]?\d+$/.test(trimmed)) return fallback;
  const n = BigInt(trimmed);
  if (n < I64_MIN || n > I64_MAX) return fallback;
  return Number(n < BigInt(min) ? min : n > BigInt(max) ? max : n);
}

function withCurrent(presets: readonly number[], current: number): number[] {
  return presets.includes(current) ? [...presets] : [...presets, current].sort((a, b) => a - b);
}

/** Idle-time choices, including a value set outside the presets (CLI, older build). */
export function idleOptions(current: number): number[] {
  return withCurrent(IDLE_PRESETS, current);
}

export function wakeEarlyOptions(current: number): number[] {
  return withCurrent(WAKE_EARLY_PRESETS, current);
}

/** Whole hours are shown as hours ("after 2 hours"), everything else as minutes. */
export function idleUnit(minutes: number): { unit: "hours" | "minutes"; count: number } {
  return minutes >= 60 && minutes % 60 === 0
    ? { unit: "hours", count: minutes / 60 }
    : { unit: "minutes", count: minutes };
}
