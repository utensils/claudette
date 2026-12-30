/** Positions and lines. A pure function of the topology and measured sizes.
 *
 *  The main path is one column and side steps another. Consecutive steps in a
 *  column are joined straight down. Every other line leaves its step sideways
 *  into the gutter between the columns, runs along a lane there, and enters its
 *  target sideways. Lines to one target share a lane. Every port has a row of
 *  its own, across both columns, so no two lines share a horizontal stretch. */
import type { Link, Topology } from "./topology";

export interface Size {
  w: number;
  h: number;
}

export interface Sizes {
  /** A step's box, as rendered at its column's width. */
  node: (key: string) => Size;
  /** A line's label, or null when the line has none. */
  label: (linkId: string) => Size | null;
  mainWidth: number;
  sideWidth: number;
  /** Room kept above the first step. */
  top: number;
}

export interface Rect extends Size {
  x: number;
  y: number;
}

export type Point = readonly [number, number];

export interface PlacedNode extends Rect {
  key: string;
  column: "main" | "side";
}

export interface PlacedLine extends Link {
  points: Point[];
  label: Rect | null;
  /** A straight drop to the next step in the column. */
  drop: boolean;
  /** A place on the line, for a control. */
  anchor: Point;
}

export interface Layout {
  nodes: PlacedNode[];
  lines: PlacedLine[];
  /** Where the main column's drops run. */
  dropX: number;
  width: number;
  height: number;
  lanes: number;
}

export const MAX_LANES = 12;

const LANE = 12;
const MIN_PORT_GAP = 22;
const MIN_ROW_GAP = 30;
/** Least distance between two ports' rows. */
const ROW_CLEARANCE = 8;
/** Where a side column's drops run, from its left edge. */
const SIDE_DROP = 60;

interface Gutter {
  link: Link;
  from: PlacedNode;
  to: PlacedNode;
  y1: number;
  y2: number;
  lane: number;
}

export function layout(topology: Topology, sizes: Sizes): Layout {
  const { main, side, links } = topology;
  const dropX = sizes.mainWidth / 2 - 8;

  // Which links drop straight down: those joining neighbours in a column.
  const drops = new Set<Link>();
  const byId = new Map(links.map((l) => [l.id, l]));
  for (const column of [main, side]) {
    for (let i = 0; i + 1 < column.length; i++) {
      const link = byId.get(JSON.stringify([column[i].key, column[i + 1].key]));
      if (link) drops.add(link);
    }
  }
  const gutter = links.filter((l) => !drops.has(l));

  let labelHeight = 0;
  for (const link of links) labelHeight = Math.max(labelHeight, sizes.label(link.id)?.h ?? 0);
  const portGap = Math.max(MIN_PORT_GAP, labelHeight + 4);
  const rowGap = Math.max(MIN_ROW_GAP, labelHeight + 14);

  const departing = new Map<string, Link[]>();
  const arriving = new Set<string>();
  for (const link of gutter) {
    const list = departing.get(link.from);
    if (list) list.push(link);
    else departing.set(link.from, [link]);
    arriving.add(link.to);
  }
  const ports = (key: string) => (departing.get(key)?.length ?? 0) + (arriving.has(key) ? 1 : 0);
  const height = (key: string) => Math.max(sizes.node(key).h, ports(key) * portGap + 12);
  /** Port rows as offsets from a node's top: arrivals first. */
  const offsets = (key: string) => {
    const count = ports(key);
    const first = height(key) / 2 - ((count - 1) * portGap) / 2;
    return Array.from({ length: count }, (_, i) => first + i * portGap);
  };

  const placed = new Map<string, PlacedNode>();
  const rows: number[] = [];
  const take = (key: string, y: number) => rows.push(...offsets(key).map((o) => y + o));

  let y = sizes.top;
  for (const { key, step } of main) {
    const pill = step?.kind === "end";
    const w = pill ? sizes.node(key).w : sizes.mainWidth;
    const x = pill ? Math.max(0, dropX - w / 2) : 0;
    placed.set(key, { key, column: "main", x, y, w, h: height(key) });
    take(key, y);
    y += height(key) + rowGap;
  }
  const mainBottom = y - rowGap;

  // A side step is level with the highest step leading to it, but below the
  // side step before it, and moved down until its ports' rows are free.
  let sideY = sizes.top;
  let sideBottom = 0;
  for (const { key } of side) {
    let level = Infinity;
    for (const link of links) {
      if (link.to !== key) continue;
      const source = placed.get(link.from);
      if (source) level = Math.min(level, source.y);
    }
    let top = Math.max(sideY, Number.isFinite(level) ? level : sideY);
    const wanted = offsets(key);
    for (let moved = true; moved; ) {
      moved = false;
      for (const offset of wanted) {
        for (const row of rows) {
          if (Math.abs(top + offset - row) < ROW_CLEARANCE) {
            top = row + ROW_CLEARANCE - offset;
            moved = true;
          }
        }
      }
    }
    placed.set(key, { key, column: "side", x: 0, y: top, w: sizes.sideWidth, h: height(key) });
    take(key, top);
    sideBottom = top + height(key);
    sideY = sideBottom + rowGap;
  }

  const middle = (n: PlacedNode) => n.y + n.h / 2;
  const arrivalY = (key: string) => placed.get(key)!.y + offsets(key)[0];
  const wires: Gutter[] = [];
  for (const [key, list] of departing) {
    const from = placed.get(key)!;
    const rowsOf = offsets(key).slice(arriving.has(key) ? 1 : 0);
    [...list]
      .sort((a, b) => middle(placed.get(a.to)!) - middle(placed.get(b.to)!))
      .forEach((link, i) => {
        wires.push({ link, from, to: placed.get(link.to)!, y1: from.y + rowsOf[i], y2: arrivalY(link.to), lane: 0 });
      });
  }

  // One lane per target, shortest nearest the main column.
  const spans = new Map<string, { lo: number; hi: number; wires: Gutter[] }>();
  for (const wire of wires) {
    const span = spans.get(wire.link.to) ?? { lo: Infinity, hi: -Infinity, wires: [] };
    span.lo = Math.min(span.lo, wire.y1, wire.y2);
    span.hi = Math.max(span.hi, wire.y1, wire.y2);
    span.wires.push(wire);
    spans.set(wire.link.to, span);
  }
  const lanes: { lo: number; hi: number }[][] = [];
  for (const span of [...spans.values()].sort((a, b) => a.hi - a.lo - (b.hi - b.lo) || a.lo - b.lo)) {
    let lane = 0;
    while (lanes[lane]?.some((o) => !(span.hi + ROW_CLEARANCE < o.lo || o.hi + ROW_CLEARANCE < span.lo))) lane++;
    (lanes[lane] ??= []).push(span);
    for (const wire of span.wires) wire.lane = lane;
  }

  // The gutter is as wide as the labels and lanes in it need.
  let dropLabel = 0;
  for (const link of drops) {
    if (placed.get(link.from)!.column === "main") dropLabel = Math.max(dropLabel, sizes.label(link.id)?.w ?? 0);
  }
  const gutterStart = Math.max(sizes.mainWidth, dropLabel ? dropX + 10 + dropLabel : 0);
  let leftLabels = 0;
  let rightLabels = 0;
  for (const { link, from } of wires) {
    const w = sizes.label(link.id)?.w ?? 0;
    if (from.column === "main") leftLabels = Math.max(leftLabels, w);
    else rightLabels = Math.max(rightLabels, w);
  }
  const firstLane = gutterStart + (leftLabels ? leftLabels + 10 : 10);
  const lastLane = firstLane + Math.max(0, lanes.length - 1) * LANE;
  // At least an arrow head's length into a side step.
  const sideX = lastLane + (rightLabels ? rightLabels + 10 : 16);
  for (const node of placed.values()) {
    if (node.column !== "side") continue;
    node.x = sideX;
  }
  for (const { key, step } of side) {
    if (step?.kind !== "end") continue;
    const node = placed.get(key)!;
    node.w = sizes.node(key).w;
    node.x = sideX + Math.max(0, SIDE_DROP - node.w / 2);
  }

  const lines: PlacedLine[] = [];
  for (const { link, from, to, y1, y2, lane } of wires) {
    const laneX = firstLane + lane * LANE;
    const edge = (n: PlacedNode) => (n.column === "side" ? n.x : n.x + n.w);
    const size = sizes.label(link.id);
    const labelX = from.column === "side" ? from.x - 5 - (size?.w ?? 0) : gutterStart + 4;
    lines.push({
      ...link,
      points: [[edge(from), y1], [laneX, y1], [laneX, y2], [edge(to), y2]],
      label: size && { x: labelX, y: y1 - size.h / 2, ...size },
      drop: false,
      anchor: [laneX, (y1 + y2) / 2],
    });
  }
  for (const link of drops) {
    const from = placed.get(link.from)!;
    const to = placed.get(link.to)!;
    const x = from.column === "main" ? dropX : sideX + SIDE_DROP;
    const top = from.y + from.h;
    const size = sizes.label(link.id);
    // Near the source, when the target sits far below it.
    const mid = top + Math.min(to.y - top, rowGap) / 2;
    lines.push({
      ...link,
      points: [[x, top], [x, to.y]],
      label: size && { x: x + 10, y: mid - size.h / 2, ...size },
      drop: true,
      anchor: [x, mid],
    });
  }

  let width = gutterStart;
  for (const node of placed.values()) width = Math.max(width, node.x + node.w);
  for (const line of lines) {
    for (const [x] of line.points) width = Math.max(width, x + 1);
    if (line.label) width = Math.max(width, line.label.x + line.label.w);
  }
  return {
    nodes: [...placed.values()],
    lines,
    dropX,
    width,
    height: Math.max(mainBottom, sideBottom),
    lanes: lanes.length,
  };
}
