import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import type { UsageTotals } from "../../../types/factory";
import { formatUsd } from "../factoryModel";
import { durationParts } from "../tracks/tracksModel";

/** Whether a set of turns has any price at all; all-unpriced shows a dash, never $0.00. */
export function isPriced(u: UsageTotals | null | undefined): u is UsageTotals {
  return !!u && u.turns > u.unpriced_turns;
}

/** "1.2M", "34k", "980" in the UI language. */
export function compactNumber(n: number, locale?: string): string {
  try {
    return new Intl.NumberFormat(locale, { notation: "compact", maximumFractionDigits: 1 }).format(n);
  } catch {
    return String(n);
  }
}

/**
 * Number, money, duration and clock formatting for the factory's Tracks and
 * Dashboard tabs in the UI language. An estimated amount always carries
 * "est.", and an amount with no price at all is a dash.
 */
export function useFormatters() {
  const { t, i18n } = useTranslation("factory");
  const locale = i18n.language;
  return useMemo(() => {
    const usd = (amount: number, estimated = false) => {
      const text = formatUsd(amount, locale);
      return estimated ? t("header.spend_estimated", { amount: text }) : text;
    };
    return {
      usd,
      /** A set of turns' cost: dash when unpriced, "est." when any part is estimated. */
      cost: (u: UsageTotals | null | undefined) =>
        isPriced(u) ? usd(u.cost, u.estimated_cost > 0) : t("header.spend_none"),
      tokens: (n: number) => compactNumber(n, locale),
      percent: (ratio: number) => {
        try {
          return new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 0 }).format(ratio);
        } catch {
          return `${Math.round(ratio * 100)}%`;
        }
      },
      duration: (ms: number) => {
        const { h, m, s } = durationParts(ms);
        if (h > 0) return t("duration.h_m", { h, m });
        if (m > 0) return t("duration.m", { m });
        return t("duration.s", { s });
      },
      /** A tick label: time of day, plus the date once the span passes a day. */
      clock: (ms: number, span: number) => {
        const opts: Intl.DateTimeFormatOptions =
          span > 36 * 3_600_000
            ? { month: "short", day: "numeric", hour: "numeric" }
            : { hour: "numeric", minute: "2-digit" };
        try {
          return new Intl.DateTimeFormat(locale, opts).format(new Date(ms));
        } catch {
          return new Date(ms).toISOString().slice(11, 16);
        }
      },
      day: (ms: number) => {
        try {
          return new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" }).format(new Date(ms));
        } catch {
          return new Date(ms).toISOString().slice(0, 10);
        }
      },
    };
  }, [t, locale]);
}
