import { geometryProblems } from "./geometry";
import { layout, MAX_LANES, type Layout, type Sizes } from "./layout";
import type { Topology, TopologyProblem } from "./topology";

export type ListReason = TopologyProblem | "geometry";

export type MapResult = { layout: Layout; reason: null } | { layout: null; reason: ListReason };

/** The layout, or why the workflow has to be a list instead. */
export function mapLayout(topology: Topology, sizes: Sizes): MapResult {
  if (topology.problem) return { layout: null, reason: topology.problem };
  const placed = layout(topology, sizes);
  if (placed.lanes > MAX_LANES) return { layout: null, reason: "too_busy" };
  if (geometryProblems(placed).length > 0) return { layout: null, reason: "geometry" };
  return { layout: placed, reason: null };
}
