import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { formatUsd } from "../factoryModel";
import type { FactoryHealth } from "../../../types/factory";
import { formatDuration } from "../shared/duration";
import { healthLine } from "../shared/health";
import type { Msg } from "./overviewModel";

export interface MsgExtras {
  /** Seconds, formatted as "18 min" and so on. */
  durations?: Record<string, number>;
  /** US dollars. */
  money?: Record<string, number>;
  /** Already-translated or literal text. */
  texts?: Record<string, string>;
}

/** Formatting for the Overview in the UI language: one place that turns a model `Msg` into a sentence. */
export function useOverviewFormat() {
  const { t, i18n } = useTranslation("factoryOverview");
  const { t: tf } = useTranslation("factory");
  const { t: tp } = useTranslation("factoryPortfolio");
  const locale = i18n.language;
  return useMemo(() => {
    // Keys built at run time (a model's `Msg`, a stall action) cannot be checked by the compiler.
    const td = t as unknown as (key: string, options?: Record<string, unknown>) => string;
    const dur = (seconds: number) => formatDuration(Math.max(0, seconds) * 1000, tf, locale);
    const usd = (amount: number) => formatUsd(amount, locale);
    const clock = (iso: string) => {
      const at = Date.parse(iso);
      if (Number.isNaN(at)) return "";
      try {
        return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(at));
      } catch {
        return new Date(at).toISOString().slice(11, 16);
      }
    };
    const msg = (m: Msg, extra: MsgExtras & { clock?: { name: string; iso: string } } = {}) => {
      const params: Record<string, string | number> = { ...m.params };
      for (const [k, v] of Object.entries(extra.durations ?? {})) params[k] = dur(v);
      for (const [k, v] of Object.entries(extra.money ?? {})) params[k] = usd(v);
      for (const [k, v] of Object.entries(extra.texts ?? {})) params[k] = v;
      if (extra.clock) params[extra.clock.name] = clock(extra.clock.iso);
      if (m.count != null) params.count = m.count;
      return td(m.key, params);
    };
    // One health sentence, worded in `shared/health.ts` (the all-factories view uses the same).
    const healthText = (health: FactoryHealth) => {
      const line = healthLine(health, {
        duration: dur,
        pause: (seconds) => formatDuration(Math.max(0, seconds) * 1000, tf, locale, { days: true }),
        usd,
      });
      return (tp as unknown as (key: string, options?: Record<string, unknown>) => string)(line.key, line.params);
    };
    return { t, td, dur, usd, clock, msg, healthText, locale };
  }, [t, tf, tp, locale]);
}
