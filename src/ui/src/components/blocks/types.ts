/** Fence tags that draw as data blocks instead of code. */
export const RICH_BLOCK_KINDS = [
  "metrics",
  "chart",
  "table",
  "status",
  "callout",
  "choice",
  "decision",
  "plan",
  "compare",
  "annotate",
  "code",
] as const;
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

/** Where a number came from: a label, never fetched. `as_of` is when. */
export interface SourceNote {
  source?: string;
  asOf?: string;
}

export interface MetricsSpec extends SourceNote {
  kind: "metrics";
  caption?: string;
  items: MetricTile[];
}

export interface ChartSeries {
  name: string;
  values: number[];
  unit?: string;
}

export interface ChartSpec extends SourceNote {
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
  /** A citation for inline rows (`"source": { "label": ... }`); never read. */
  sourceLabel?: string;
  asOf?: string;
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

export type CalloutKind = "ask" | "risk" | "note" | "caveat";

export interface CalloutSpec {
  kind: "callout";
  level: CalloutKind;
  text: string;
  by?: string;
}

export interface ChoiceOption {
  id: string;
  name: string;
  cells: string[];
  recommended: boolean;
}

export interface ChoiceSpec {
  kind: "choice";
  caption: string;
  criteria: string[];
  options: ChoiceOption[];
}

export interface DecisionSpec {
  kind: "decision";
  decided: string;
  because: string;
  rejected: string[];
  revisitIf?: string;
  supersedes?: string;
}

export const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] as const;
export type Weekday = (typeof WEEKDAYS)[number];

export interface PlanStep {
  name: string;
  /** An offset from today (or this week), or a weekday name (unit day). */
  start: number | Weekday;
  /** Length in `unit`s. */
  length: number;
  visible: boolean;
}

export interface PlanSpec {
  kind: "plan";
  caption: string;
  unit: "day" | "week";
  steps: PlanStep[];
}

export interface CompareSpec {
  kind: "compare";
  before: string;
  after: string;
  /** Both paths are images, or both are text files. */
  media: "image" | "text";
  labels?: [string, string];
  alt?: [string, string];
  mode: "side" | "slider";
}

export interface AnnotatePin {
  x: number;
  y: number;
  text: string;
}

export interface AnnotateSpec {
  kind: "annotate";
  image: string;
  alt?: string;
  pins: AnnotatePin[];
}

export interface CodeSpec {
  kind: "code";
  path: string;
  commit?: string;
  from: number;
  to: number;
  highlight?: { from: number; to: number };
  diffFrom?: string;
}

export type RichBlockSpec =
  | MetricsSpec
  | ChartSpec
  | TableSpec
  | StatusSpec
  | CalloutSpec
  | ChoiceSpec
  | DecisionSpec
  | PlanSpec
  | CompareSpec
  | AnnotateSpec
  | CodeSpec;

/**
 * `field` is the JSON path of the failing value (`join` notation, "" for the
 * root). `notABlock` marks a fence that is not a block at all (D16): a `code`
 * / `plan` fence that is not a block object, or a newer kind whose body is not
 * JSON and does not open like an object. The chat shows the plain code block
 * with no error frame.
 */
export type ParseResult<T> =
  | { ok: true; spec: T }
  | { ok: false; error: string; field?: string; notABlock?: boolean };
