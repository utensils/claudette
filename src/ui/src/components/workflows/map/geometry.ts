/** Checks a layout for what a reader could not follow. A layout with any
 *  finding is shown as a list instead. */
import type { Layout, Point, Rect } from "./layout";

/** Parallel lines closer than this read as one. */
const CLEARANCE = 4;

interface Segment extends Rect {
  to: string;
  line: string;
  flat: boolean;
}

/** Whether two open rectangles share any area. */
const overlap = (a: Rect, b: Rect) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

function segment(to: string, line: string, [ax, ay]: Point, [bx, by]: Point): Segment {
  return { to, line, flat: ay === by, x: Math.min(ax, bx), y: Math.min(ay, by), w: Math.abs(bx - ax), h: Math.abs(by - ay) };
}

function shared(a: Segment, b: Segment): boolean {
  if (a.flat !== b.flat) return false;
  if (a.flat) return Math.abs(a.y - b.y) < CLEARANCE && a.x < b.x + b.w && b.x < a.x + a.w;
  return Math.abs(a.x - b.x) < CLEARANCE && a.y < b.y + b.h && b.y < a.y + a.h;
}

export function geometryProblems(layout: Layout): string[] {
  const found: string[] = [];
  const { nodes, lines } = layout;
  const inside = (r: Rect) => r.x >= 0 && r.y >= 0 && r.x + r.w <= layout.width && r.y + r.h <= layout.height;
  nodes.forEach((a, i) => {
    if (!inside(a)) found.push(`step ${a.key} is outside the map`);
    for (const b of nodes.slice(i + 1)) if (overlap(a, b)) found.push(`steps ${a.key} and ${b.key} overlap`);
  });
  const segments: Segment[] = [];
  for (const line of lines) {
    for (let i = 0; i + 1 < line.points.length; i++) {
      const s = segment(line.to, line.id, line.points[i], line.points[i + 1]);
      segments.push(s);
      if (!inside(s)) found.push(`line ${line.id} is outside the map`);
      // A hair's width, so a line along a box's inside counts and one that
      // only ends on its edge does not.
      const thin = { x: s.x, y: s.y, w: s.w || 0.01, h: s.h || 0.01 };
      for (const node of nodes) if (overlap(thin, node)) found.push(`line ${line.id} crosses step ${node.key}`);
      for (const other of lines) {
        if (other !== line && other.label && overlap(thin, other.label)) {
          found.push(`line ${line.id} crosses the label of ${other.id}`);
        }
      }
    }
  }
  segments.forEach((a, i) => {
    for (const b of segments.slice(i + 1)) {
      if (a.to !== b.to && shared(a, b)) found.push(`lines ${a.line} and ${b.line} share a stretch`);
    }
  });
  lines.forEach((line, i) => {
    const label = line.label;
    if (!label) return;
    if (!inside(label)) found.push(`label of ${line.id} is outside the map`);
    for (const node of nodes) if (overlap(label, node)) found.push(`label of ${line.id} is on step ${node.key}`);
    for (const other of lines.slice(i + 1)) {
      if (other.label && overlap(label, other.label)) found.push(`labels of ${line.id} and ${other.id} overlap`);
    }
  });
  return found;
}
