/** Fence tags that draw as data blocks instead of code. */
export const RICH_BLOCK_KINDS = ["metrics", "chart", "table", "status"] as const;
export type RichBlockKind = (typeof RICH_BLOCK_KINDS)[number];

export function isRichBlockKind(value: string): value is RichBlockKind {
  return (RICH_BLOCK_KINDS as readonly string[]).includes(value);
}

export type Tone = "better" | "worse" | "neutral";

export interface MetricTile {
  label: string;
  value: string;
  delta?: string;
  tone: Tone;
  series?: number[];
}

export interface MetricsSpec {
  kind: "metrics";
  caption?: string;
  items: MetricTile[];
}

export interface ChartSeries {
  name: string;
  values: number[];
  unit?: string;
}

export interface ChartSpec {
  kind: "chart";
  type: "bar" | "line";
  /** Names the data in the header; `title` states the finding. */
  caption?: string;
  title?: string;
  x: string[];
  series: ChartSeries[];
  /** Index into `x` of the one coral mark (on series 1), if the agent asked for one. */
  highlight?: { index: number; label?: string };
}

export type CellValue = string | number | boolean | null;
export type TableRow = Record<string, CellValue>;

export interface TableColumn {
  key: string;
  label: string;
  unit?: string;
  mono?: boolean;
  align?: "left" | "right";
  tone?: "higher-is-better" | "lower-is-better";
}

export interface TableSort {
  key: string;
  dir: "asc" | "desc";
}

export interface TableSpec {
  kind: "table";
  caption?: string;
  columns: TableColumn[];
  /** Inline rows; absent when the rows come from `source`. */
  rows?: TableRow[];
  /** Workspace-relative CSV or JSON file holding the rows. */
  source?: string;
  sort?: TableSort;
  limit?: number;
}

export type StatusGlyphState = "done" | "stopped" | "running" | "idle" | "needs-you" | "sleeping";

export interface StatusItem {
  name: string;
  /** The state as the agent wrote it, lower-cased. */
  state: string;
  meta?: string;
}

export interface StatusSpec {
  kind: "status";
  caption?: string;
  items: StatusItem[];
}

export type RichBlockSpec = MetricsSpec | ChartSpec | TableSpec | StatusSpec;

export type ParseResult<T> = { ok: true; spec: T } | { ok: false; error: string };
