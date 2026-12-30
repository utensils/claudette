import { useState, type CSSProperties } from "react";
import { useElementWidth } from "./useElementWidth";

/** The gap between the map and its panel, and the room a list of steps takes. */
const SPLIT_GAP = 20;
const LIST_WIDTH = 520;
const LEAST_LIST_WIDTH = 420;

/**
 * Where the step panel goes: beside the map only where both fit, never over it.
 * The map takes no more than its own width, so the panel stays next to it
 * however wide the window is.
 */
export function useBesideMap(panelWidth: number) {
  const [split, width] = useElementWidth();
  const [mapWidth, setMapWidth] = useState<number | null>(null);
  const beside = width === 0 || width >= (mapWidth ?? LEAST_LIST_WIDTH) + SPLIT_GAP + panelWidth;
  const mapStyle: CSSProperties = { flex: `0 1 ${Math.ceil(mapWidth ?? LIST_WIDTH)}px`, minWidth: 0 };
  return { split, beside, mapStyle, setMapWidth };
}
