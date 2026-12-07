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
  str,
} from "./fields";
import { sourcePathProblem } from "./sourcePath";
import type {
  CellValue,
  ChartSpec,
  MetricsSpec,
  ParseResult,
  RichBlockKind,
  RichBlockSpec,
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
} as const;

/** Parse and validate the JSON body of a rich block fence. Never throws. */
export function parseRichBlock(kind: RichBlockKind, source: string): ParseResult<RichBlockSpec> {
  let data: unknown;
  try {
    data = JSON.parse(source);
  } catch (e) {
    const detail = e instanceof Error ? e.message : String(e);
    return { ok: false, error: `Not valid JSON: ${detail}` };
  }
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
    }
  } catch (e) {
    if (e instanceof SpecError) return { ok: false, error: e.message };
    throw e;
  }
}

/** A bare list, or `{ items: [...] }`. Returns the list and its path. */
function itemsOf(data: unknown): { items: unknown; path: string; root: Record<string, unknown> | null } {
  if (Array.isArray(data)) return { items: data, path: "items", root: null };
  const root = obj(data, "");
  return { items: root.items, path: "items", root };
}

export function parseMetrics(data: unknown): MetricsSpec {
  const { items, path, root } = itemsOf(data);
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
  return { kind: "metrics", caption, items: tiles };
}

export function parseChart(data: unknown): ChartSpec {
  const o = obj(data, "");
  const type = oneOf(o.type, "type", ["bar", "line"] as const);
  const x = list(o.x, "x", 1, LIMITS.chartPoints).map((v, i) => label(v, join("x", i)));
  const rawSeries = list(o.series, "series", 1, LIMITS.chartSeries);
  if (x.length * rawSeries.length > LIMITS.chartPoints) {
    throw new SpecError(
      `series has ${x.length * rawSeries.length} points in all, the most is ${LIMITS.chartPoints}`,
    );
  }
  const series = rawSeries.map((raw, i) => {
    const p = join("series", i);
    const s = obj(raw, p);
    const values = numbers(s.values, join(p, "values"), 0, LIMITS.chartPoints);
    if (values.length !== x.length) {
      throw new SpecError(
        `${join(p, "values")} has ${values.length} values, expected ${x.length} (one per x)`,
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
    if (keys.has(key)) throw new SpecError(`${join(p, "key")} "${key}" is used twice`);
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
  if (hasRows && hasSource) throw new SpecError("give rows or source, not both");
  let source: string | undefined;
  if (hasSource) {
    source = str(o.source, "source").trim();
    const problem = sourcePathProblem(source);
    if (problem) throw new SpecError(`source ${problem}`);
  }
  const rows = hasSource ? undefined : parseRows(o.rows, "rows", columns, LIMITS.tableRows);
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
  return { kind: "table", caption: optStr(o.caption, "caption"), columns, rows, source, sort, limit };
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
