/** Pure geometry for ChartBlock: scales, ticks and x-label thinning. */

export interface Scale {
  min: number;
  max: number;
  ticks: number[];
}

function niceStep(raw: number): number {
  if (!(raw > 0)) return 1;
  const exp = 10 ** Math.floor(Math.log10(raw));
  const f = raw / exp;
  const nice = f <= 1 ? 1 : f <= 2 ? 2 : f <= 2.5 ? 2.5 : f <= 5 ? 5 : 10;
  return nice * exp;
}

/** A y scale that always includes zero, rounded out to nice ticks. */
export function niceScale(values: number[], tickCount = 3): Scale {
  let lo = Math.min(0, ...values);
  let hi = Math.max(0, ...values);
  if (hi === lo) hi = lo + 1;
  const step = niceStep((hi - lo) / Math.max(1, tickCount - 1));
  lo = Math.floor(lo / step) * step;
  hi = Math.ceil(hi / step) * step;
  const steps = Math.round((hi - lo) / step);
  const ticks: number[] = [];
  // Step by integer index and snap near-zero float drift back to 0 so
  // decimal steps (0.1, 0.2) never produce 5.55e-17 or -0 tick labels.
  for (let k = 0; k <= steps; k++) {
    const raw = lo + k * step;
    ticks.push(Math.abs(raw) < step * 1e-9 ? 0 : Number(raw.toPrecision(12)));
  }
  return { min: lo, max: hi, ticks };
}

/** Approximate width of one mono axis character at 11px. */
const AXIS_CHAR_PX = 7;
const AXIS_LABEL_GAP_PX = 12;

/**
 * Which x labels to draw so they don't collide at this width. Counts back
 * from the last label (usually the latest, most relevant point) in equal
 * steps.
 */
export function visibleLabelIndices(labels: string[], plotWidth: number): number[] {
  const count = labels.length;
  if (count === 0) return [];
  const longest = Math.max(1, ...labels.map((l) => l.length));
  const slot = longest * AXIS_CHAR_PX + AXIS_LABEL_GAP_PX;
  const fit = Math.max(1, Math.floor(plotWidth / slot));
  const step = Math.max(1, Math.ceil(count / fit));
  const out: number[] = [];
  for (let i = count - 1; i >= 0; i -= step) out.push(i);
  return out.reverse();
}

/** Index of the x slot under a pointer at `offset` px into the plot. */
export function slotAt(offset: number, plotWidth: number, count: number, type: "bar" | "line"): number {
  if (count <= 1) return 0;
  const raw =
    type === "bar"
      ? Math.floor((offset / plotWidth) * count)
      : Math.round((offset / plotWidth) * (count - 1));
  return Math.min(count - 1, Math.max(0, raw));
}
