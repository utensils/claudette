const NUMBER_FORMAT = new Intl.NumberFormat("en-US", { maximumFractionDigits: 2 });

/** A number for display, with a real minus sign (−). */
export function formatNumber(n: number): string {
  return NUMBER_FORMAT.format(n).replace("-", "−");
}

/** `41.2s`, `96%`, `8.7 min`: one-character units hug the number. */
export function withUnit(text: string, unit?: string): string {
  if (!unit) return text;
  return unit.length === 1 ? `${text}${unit}` : `${text} ${unit}`;
}

/** `+0.4`, `−0.3`, `0` for change columns. */
export function formatSigned(n: number): string {
  if (n > 0) return `+${formatNumber(n)}`;
  return formatNumber(n);
}
