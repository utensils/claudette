const NUMBER_FORMAT = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });
const SMALL_NUMBER_FORMAT = new Intl.NumberFormat("en-US", { maximumSignificantDigits: 3 });

/** A number for display, with a real minus sign (−). Keeps small non-zero
 *  values legible instead of collapsing them to "0", and never emits "−0". */
export function formatNumber(n: number): string {
  const clean = Object.is(n, -0) ? 0 : n;
  const formatter = clean !== 0 && Math.abs(clean) < 0.01 ? SMALL_NUMBER_FORMAT : NUMBER_FORMAT;
  const formatted = formatter.format(clean);
  return formatted === "-0" ? "0" : formatted.replace("-", "−");
}

/** `41.2s`, `96%`, `8.7 min`: one-character units hug the number. */
export function withUnit(text: string, unit?: string): string {
  if (!unit) return text;
  return unit.length === 1 ? `${text}${unit}` : `${text} ${unit}`;
}

/** `+0.4`, `−0.3`, `0` for change columns. */
export function formatSigned(n: number): string {
  const formatted = formatNumber(n);
  if (n > 0 && formatted !== "0") return `+${formatted}`;
  return formatted;
}
