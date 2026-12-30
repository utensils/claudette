// Formatting for the relay "Connections" panel (issue 1130). Pure, so it is
// tested without rendering.

import type { RelayPathKind } from "../../../../types/relay";

/** The label key of each path. */
export const PATH_LABEL_KEYS = {
  pipe: "relay_stats_path_pipe",
  direct: "relay_stats_path_direct",
  iroh: "relay_stats_path_iroh",
} as const satisfies Record<RelayPathKind, string>;

const BYTE_UNITS = ["byte", "kilobyte", "megabyte", "gigabyte", "terabyte"] as const;

/** `999 B`, `2.5 kB` (fr: `2,5 ko`): localized units, powers of 1000. */
export function formatBytes(n: number, locale: string): string {
  let value = Math.max(0, n);
  let unit = 0;
  while (value >= 1000 && unit < BYTE_UNITS.length - 1) {
    value /= 1000;
    unit += 1;
  }
  // The narrow unit symbol ("B", "kB", "o", "ko"), spaced from the number:
  // the short form spells out "byte" in English.
  const parts = new Intl.NumberFormat(locale, {
    style: "unit",
    unit: BYTE_UNITS[unit],
    unitDisplay: "narrow",
    maximumFractionDigits: unit === 0 ? 0 : 1,
  }).formatToParts(value);
  const symbol = parts.filter((p) => p.type === "unit").map((p) => p.value).join("");
  const number = parts
    .filter((p) => p.type !== "unit" && p.type !== "literal")
    .map((p) => p.value)
    .join("");
  return `${number}\u00a0${symbol}`;
}

type DurationKey =
  | "relay_stats_duration_dh"
  | "relay_stats_duration_hm"
  | "relay_stats_duration_ms"
  | "relay_stats_duration_s";

/** A duration as a translation key and its values: the two largest units. */
export function durationParts(ms: number): { key: DurationKey; values: Record<string, number> } {
  const s = Math.floor(Math.max(0, ms) / 1000);
  const d = Math.floor(s / 86_400);
  const h = Math.floor(s / 3600) % 24;
  const m = Math.floor(s / 60) % 60;
  const sec = s % 60;
  if (d > 0) return { key: "relay_stats_duration_dh", values: { d, h } };
  if (h > 0) return { key: "relay_stats_duration_hm", values: { h, m } };
  if (m > 0) return { key: "relay_stats_duration_ms", values: { m, s: sec } };
  return { key: "relay_stats_duration_s", values: { s: sec } };
}

/** `YYYY-MM-DD` of a Unix time in ms, in the user's locale. */
export function formatDate(ms: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "medium" }).format(new Date(ms));
}
