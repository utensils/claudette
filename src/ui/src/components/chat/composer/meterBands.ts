// Fill bands and colours shared by the composer's context meter and its
// usage-limit bar. Kept free of i18n so components can import it without
// initialising the translation runtime.

export type SegmentedBand = "normal" | "warn" | "critical";

export function segmentedBand(ratio: number): SegmentedBand {
  if (ratio >= 0.85) return "critical";
  if (ratio >= 0.60) return "warn";
  return "normal";
}

/** Fill colour for a context or usage meter. Neutral until the meter
 *  nears its limit: coral is reserved for running state and Send. */
export function segmentedColor(band: SegmentedBand): string {
  switch (band) {
    case "normal":
      return "var(--data-base)";
    case "warn":
      return "var(--badge-ask)";
    case "critical":
      return "var(--status-stopped)";
  }
}

/** The composer's usage-limit bar: same bands and colours as the context
 *  meter, so it reads neutral until the limit is near. */
export function usageBarColor(utilization: number): string {
  return segmentedColor(segmentedBand(utilization));
}
