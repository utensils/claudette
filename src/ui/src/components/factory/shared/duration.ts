import type { TFunction } from "i18next";
import { durationParts } from "../tracks/tracksModel";

/**
 * "18 min", "2 h 10 min", "45 s", or with `days` "2 days", in the UI
 * language. Words come from the `factory:duration` keys; whole days use
 * `Intl` so no per-locale plural keys are needed. A duration of a day or
 * more without `days` stays in hours ("30 h 5 min").
 */
export function formatDuration(
  ms: number,
  t: TFunction<"factory">,
  locale?: string,
  options: { days?: boolean } = {},
): string {
  const { h, m, s } = durationParts(ms);
  if (options.days && h >= 24) {
    const days = Math.floor(h / 24);
    try {
      return new Intl.NumberFormat(locale, { style: "unit", unit: "day", unitDisplay: "long" }).format(days);
    } catch {
      return `${days} d`;
    }
  }
  if (h > 0) return t("duration.h_m", { h, m });
  if (m > 0) return t("duration.m", { m });
  return t("duration.s", { s });
}
