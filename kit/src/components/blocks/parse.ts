import {
  SpecError,
  fail,
  join,
  label,
  list,
  num,
  numbers,
  obj,
  oneOf,
  optBool,
  optOneOf,
  optStr,
  optStrMax,
  str,
} from "./fields";
import { repairJson } from "./jsonRepair";
import { looksLikeUrl, sourcePathProblem } from "./sourcePath";
import {
  isBlockObject,
  parseAnnotate,
  parseCallout,
  parseChoice,
  parseCode,
  parseCompare,
  parseDecision,
  parsePlan,
} from "./parseDecisions";
import type {
  CellValue,
  ChartSpec,
  MetricsSpec,
  ParseResult,
  RichBlockKind,
  RichBlockSpec,
  SourceNote,
  StatusSpec,
  TableColumn,
  TableRow,
  TableSpec,
} from "./types";

/** Size caps: past these a block is an error, not a slow render. */
export const LIMITS = {
  metricTiles: 4,
  sparklinePoints: 60,
  chartSeries: 3,
  chartPoints: 400,
  tableColumns: 20,
  tableRows: 500,
  statusItems: 100,
  asOf: 40,
} as const;

const NEW_KINDS: ReadonlySet<RichBlockKind> = new Set<RichBlockKind>([
  "callout",
  "choice",
  "decision",
  "plan",
  "compare",
  "annotate",
  "code",
]);

/**
 * Kinds no one tags real code with, so a body that opens like a JSON object
 * but fails to parse is a broken block, not code.
 */
const NEVER_CODE_KINDS: ReadonlySet<RichBlockKind> = new Set<RichBlockKind>([
  "callout",
  "choice",
  "decision",
  "compare",
  "annotate",
]);

export interface ParseOptions {
  /**
   * Try {@link repairJson} on a body that is not valid JSON. Off while a
   * block is still streaming, where an unfinished body would be "repaired"
   * into a truncated block.
   */
  repair?: boolean;
}

/** Parse and validate the JSON body of a rich block fence. Never throws. */
export function parseRichBlock(
  kind: RichBlockKind,
  source: string,
  options: ParseOptions = {},
): ParseResult<RichBlockSpec> {
  let data: unknown;
  try {
    data = JSON.parse(source);
  } catch (e) {
    const repaired = options.repair ? parseRepaired(source) : undefined;
    if (repaired !== undefined) {
      data = repaired;
    } else {
      // A fence of a kind older transcripts may already hold, with a body that
      // is not JSON at all, is ordinary code (D1, D16). The four original kinds
      // keep their error card, as does a never-code kind whose body opens like
      // a JSON object: that is a block the agent got wrong, and showing it as
      // plain code hides the mistake.
      const looksLikeObject = source.trimStart().startsWith("{");
      if (NEW_KINDS.has(kind) && !(NEVER_CODE_KINDS.has(kind) && looksLikeObject)) {
        return { ok: false, error: "Not a block", notABlock: true };
      }
      const detail = e instanceof Error ? e.message : String(e);
      return { ok: false, error: `Not valid JSON: ${detail}`, field: "" };
    }
  }
  if (kind === "code" && !isBlockObject(data, "path")) return { ok: false, error: "Not a block", notABlock: true };
  if (kind === "plan" && !isBlockObject(data, "steps")) return { ok: false, error: "Not a block", notABlock: true };
  try {
    switch (kind) {
      case "metrics":
        return { ok: true, spec: parseMetrics(data) };
      case "chart":
        return { ok: true, spec: parseChart(data) };
      case "table":
        return { ok: true, spec: parseTable(data) };
      case "status":
        return { ok: true, spec: parseStatus(data) };
      case "callout":
        return { ok: true, spec: parseCallout(data) };
      case "choice":
        return { ok: true, spec: parseChoice(data) };
      case "decision":
        return { ok: true, spec: parseDecision(data) };
      case "plan":
        return { ok: true, spec: parsePlan(data) };
      case "compare":
        return { ok: true, spec: parseCompare(data) };
      case "annotate":
        return { ok: true, spec: parseAnnotate(data) };
      case "code":
        return { ok: true, spec: parseCode(data) };
    }
  } catch (e) {
    if (e instanceof SpecError) return { ok: false, error: e.message, field: e.field };
    throw e;
  }
}

/** The repaired body's value, or undefined when it cannot be repaired. */
function parseRepaired(source: string): unknown {
  const repaired = repairJson(source);
  if (repaired === null) return undefined;
  try {
    return JSON.parse(repaired);
  } catch {
    return undefined;
  }
}

/** A bare list, or `{ items: [...] }`. Returns the list and its path. */
function itemsOf(data: unknown): { items: unknown; path: string; root: Record<string, unknown> | null } {
  if (Array.isArray(data)) return { items: data, path: "items", root: null };
  const root = obj(data, "");
  return { items: root.items, path: "items", root };
}

/** A source label: shown, never fetched, so a URL is an error. */
export function parseSourceLabel(value: unknown, path: string): string | undefined {
  if (value === undefined || value === null) return undefined;
  const text = str(value, path);
  if (looksLikeUrl(text)) fail(path, text, "a label, not a URL (a source is shown, never fetched)");
  return text;
}

function sourceNote(root: Record<string, unknown> | null): SourceNote {
  if (!root) return {};
  return {
    source: parseSourceLabel(root.source, "source"),
    asOf: optStrMax(root.as_of, "as_of", LIMITS.asOf),
  };
}

export function parseMetrics(data: unknown): MetricsSpec {
  let items: unknown;
  let path = "items";
  let root: Record<string, unknown> | null = null;
  if (Array.isArray(data)) {
    items = data;
  } else {
    root = obj(data, "");
    const hasItems = root.items !== undefined && root.items !== null;
    const hasTiles = root.tiles !== undefined && root.tiles !== null;
    if (hasItems && hasTiles) throw new SpecError("give items or tiles, not both", "tiles");
    path = hasItems ? "items" : "tiles";
    items = hasTiles ? root.tiles : root.items;
  }
  const tiles = list(items, path, 1, LIMITS.metricTiles).map((raw, i) => {
    const p = join(path, i);
    const o = obj(raw, p);
    const series =
      o.series === undefined || o.series === null
        ? undefined
        : numbers(o.series, join(p, "series"), 1, LIMITS.sparklinePoints);
    return {
      label: str(o.label, join(p, "label")),
      value: label(o.value, join(p, "value")),
      delta: o.delta === undefined || o.delta === null ? undefined : label(o.delta, join(p, "delta")),
      tone: optOneOf(o.tone, join(p, "tone"), ["better", "worse", "neutral"] as const) ?? "neutral",
      series,
    };
  });
  const caption = root ? optStr(root.caption, "caption") : undefined;
  return { kind: "metrics", caption, items: tiles, ...sourceNote(root) };
}

export function parseChart(data: unknown): ChartSpec {
  const o = obj(data, "");
  const type = oneOf(o.type, "type", ["bar", "line"] as const);
  const x = list(o.x, "x", 1, LIMITS.chartPoints).map((v, i) => label(v, join("x", i)));
  const rawSeries = list(o.series, "series", 1, LIMITS.chartSeries);
  if (x.length * rawSeries.length > LIMITS.chartPoints) {
    throw new SpecError(
      `series has ${x.length * rawSeries.length} points in all, the most is ${LIMITS.chartPoints}`,
      "series",
    );
  }
  const series = rawSeries.map((raw, i) => {
    const p = join("series", i);
    const s = obj(raw, p);
    const values = numbers(s.values, join(p, "values"), 0, LIMITS.chartPoints);
    if (values.length !== x.length) {
      throw new SpecError(
        `${join(p, "values")} has ${values.length} values, expected ${x.length} (one per x)`,
        join(p, "values"),
      );
    }
    return { name: str(s.name, join(p, "name")), values, unit: optStr(s.unit, join(p, "unit")) };
  });
  let highlight: ChartSpec["highlight"];
  if (o.highlight !== undefined && o.highlight !== null) {
    const h = obj(o.highlight, "highlight");
    const target = label(h.x, "highlight.x");
    const index = x.indexOf(target);
    if (index < 0) fail("highlight.x", h.x, "one of the x values");
    highlight = { index, label: optStr(h.label, "highlight.label") };
  }
  return {
    kind: "chart",
    type,
    caption: optStr(o.caption, "caption"),
    title: optStr(o.title, "title"),
    x,
    series,
    highlight,
    ...sourceNote(o),
  };
}

function cell(value: unknown, path: string): CellValue {
  if (value === null || value === undefined) return null;
  if (typeof value === "string" || typeof value === "boolean") return value;
  if (typeof value === "number" && Number.isFinite(value)) return value;
  return fail(path, value, "text, a number, true/false or null");
}

/** Validate table rows against the declared columns (shared with `source`). */
export function parseRows(value: unknown, path: string, columns: TableColumn[], max: number): TableRow[] {
  return list(value, path, 0, max).map((raw, i) => {
    const p = join(path, i);
    const r = obj(raw, p);
    const row: TableRow = {};
    for (const col of columns) {
      const rawCell = Object.prototype.hasOwnProperty.call(r, col.key) ? r[col.key] : undefined;
      const parsedCell = cell(rawCell, join(p, col.key));
      if (col.key === "__proto__") {
        Object.defineProperty(row, col.key, {
          value: parsedCell,
          enumerable: true,
          writable: true,
          configurable: true,
        });
      } else {
        row[col.key] = parsedCell;
      }
    }
    return row;
  });
}

export function parseTable(data: unknown): TableSpec {
  const o = obj(data, "");
  const keys = new Set<string>();
  const columns = list(o.columns, "columns", 1, LIMITS.tableColumns).map((raw, i): TableColumn => {
    const p = join("columns", i);
    const c = obj(raw, p);
    const key = str(c.key, join(p, "key"));
    if (keys.has(key)) throw new SpecError(`${join(p, "key")} "${key}" is used twice`, join(p, "key"));
    keys.add(key);
    return {
      key,
      label: optStr(c.label, join(p, "label")) ?? key,
      unit: optStr(c.unit, join(p, "unit")),
      mono: optBool(c.mono, join(p, "mono")),
      align: optOneOf(c.align, join(p, "align"), ["left", "right"] as const),
      tone: optOneOf(c.tone, join(p, "tone"), ["higher-is-better", "lower-is-better"] as const),
    };
  });
  const hasRows = o.rows !== undefined && o.rows !== null;
  const hasSource = o.source !== undefined && o.source !== null;
  let source: string | undefined;
  let sourceLabel: string | undefined;
  if (hasSource && typeof o.source === "object" && !Array.isArray(o.source)) {
    // A citation for inline rows; the label is shown and never read.
    const s = obj(o.source, "source");
    sourceLabel = parseSourceLabel(s.label, "source.label");
    if (sourceLabel === undefined) fail("source.label", s.label, "text");
  } else if (hasSource) {
    if (hasRows) throw new SpecError("give rows or source, not both", "source");
    source = str(o.source, "source").trim();
    const problem = sourcePathProblem(source);
    if (problem) throw new SpecError(`source ${problem}`, "source");
  }
  const rows = source !== undefined ? undefined : parseRows(o.rows, "rows", columns, LIMITS.tableRows);
  let sort: TableSpec["sort"];
  if (o.sort !== undefined && o.sort !== null) {
    const s = obj(o.sort, "sort");
    const key = str(s.key, "sort.key");
    if (!keys.has(key)) fail("sort.key", key, "one of the column keys");
    sort = { key, dir: optOneOf(s.dir, "sort.dir", ["asc", "desc"] as const) ?? "asc" };
  }
  let limit: number | undefined;
  if (o.limit !== undefined && o.limit !== null) {
    limit = num(o.limit, "limit");
    if (!Number.isInteger(limit) || limit < 1) fail("limit", o.limit, "a whole number above 0");
  }
  const asOf = optStrMax(o.as_of, "as_of", LIMITS.asOf);
  return { kind: "table", caption: optStr(o.caption, "caption"), columns, rows, source, sourceLabel, asOf, sort, limit };
}

export function parseStatus(data: unknown): StatusSpec {
  const { items, path, root } = itemsOf(data);
  const parsed = list(items, path, 1, LIMITS.statusItems).map((raw, i) => {
    const p = join(path, i);
    const o = obj(raw, p);
    const meta = o.meta === undefined || o.meta === null ? undefined : label(o.meta, join(p, "meta"));
    return {
      name: str(o.name, join(p, "name")),
      state: str(o.state, join(p, "state")).trim().toLowerCase(),
      meta,
    };
  });
  const caption = root ? optStr(root.caption, "caption") : undefined;
  return { kind: "status", caption, items: parsed };
}
