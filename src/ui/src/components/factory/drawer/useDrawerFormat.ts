import { useTranslation } from "react-i18next";
import { formatUsd } from "../factoryModel";
import { formatDuration } from "../shared/duration";

/** Clock time of a stored timestamp in the UI language; empty when it does not parse. */
export function clockOf(iso: string, locale: string): string {
  const at = Date.parse(iso);
  if (Number.isNaN(at)) return "";
  try {
    return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(at));
  } catch {
    return new Date(at).toISOString().slice(11, 16);
  }
}

/**
 * Formatting for the drawer in the UI language. `t` reads `factoryDetail`;
 * `tf` reads `factory` (stage, verdict and duration words the board already
 * uses). `td` is `t` for keys built at run time, which the compiler cannot check.
 */
export function useDrawerFormat() {
  const { t, i18n } = useTranslation("factoryDetail");
  const { t: tf } = useTranslation("factory");
  const locale = i18n.language;
  const td = t as unknown as (key: string, options?: Record<string, unknown>) => string;
  const tfd = tf as unknown as (key: string, options?: Record<string, unknown>) => string;
  return {
    t,
    td,
    tf,
    tfd,
    locale,
    usd: (amount: number) => formatUsd(amount, locale),
    dur: (seconds: number) => formatDuration(Math.max(0, seconds) * 1000, tf, locale),
    clock: (iso: string) => clockOf(iso, locale),
  };
}
