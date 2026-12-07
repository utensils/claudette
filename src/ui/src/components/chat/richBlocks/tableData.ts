import { parseCsv, countCsvRows } from "../../../utils/csvParse";
import { SpecError } from "./fields";
import { parseRows } from "./parse";
import type { CellValue, TableColumn, TableRow, TableSort } from "./types";

/** Most rows a `source` file may feed one table. */
export const SOURCE_ROW_LIMIT = 5000;

export function readCell(row: TableRow, key: string): CellValue {
  return Object.prototype.hasOwnProperty.call(row, key) ? row[key] : null;
}

export function isNumericColumn(rows: TableRow[], key: string): boolean {
  let seen = false;
  for (const row of rows) {
    const v = readCell(row, key);
    if (v === null || v === undefined) continue;
    if (typeof v !== "number") return false;
    seen = true;
  }
  return seen;
}

function compareCells(a: CellValue, b: CellValue): number {
  if (typeof a === "number" && typeof b === "number") return a - b;
  return String(a).localeCompare(String(b), undefined, { numeric: true });
}

/** Stable sort; empty cells always go last whatever the direction. */
export function sortRows(rows: TableRow[], sort: TableSort | undefined): TableRow[] {
  if (!sort) return rows;
  const sign = sort.dir === "asc" ? 1 : -1;
  return rows
    .map((row, i) => ({ row, i }))
    .sort((x, y) => {
      const a = readCell(x.row, sort.key);
      const b = readCell(y.row, sort.key);
      const aEmpty = a === null || a === undefined || a === "";
      const bEmpty = b === null || b === undefined || b === "";
      if (aEmpty || bEmpty) return aEmpty === bEmpty ? x.i - y.i : aEmpty ? 1 : -1;
      return sign * compareCells(a, b) || x.i - y.i;
    })
    .map(({ row }) => row);
}

/** Next sort after clicking a header: same column flips, a new one starts
 *  descending for numbers (biggest first) and ascending for text. */
export function nextSort(current: TableSort | undefined, key: string, numeric: boolean): TableSort {
  if (current?.key === key) return { key, dir: current.dir === "asc" ? "desc" : "asc" };
  return { key, dir: numeric ? "desc" : "asc" };
}

function csvField(value: CellValue): string {
  const text = value === null || value === undefined ? "" : String(value);
  return /[",\n\r]/.test(text) ? `"${text.replace(/"/g, '""')}"` : text;
}

export function toCsv(columns: TableColumn[], rows: TableRow[]): string {
  const header = columns.map((c) => csvField(c.unit ? `${c.label} (${c.unit})` : c.label));
  const body = rows.map((row) => columns.map((c) => csvField(readCell(row, c.key))).join(","));
  return [header.join(","), ...body].join("\n");
}

/** Which way a change cell leans, given the column's declared tone. */
export function cellTone(value: CellValue, tone: TableColumn["tone"]): "good" | "bad" | null {
  if (!tone || typeof value !== "number" || value === 0) return null;
  const up = value > 0;
  return up === (tone === "higher-is-better") ? "good" : "bad";
}

const NUMERIC_TEXT = /^[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?$/i;

function coerce(text: string): CellValue {
  const trimmed = text.trim();
  if (trimmed === "") return null;
  if (NUMERIC_TEXT.test(trimmed)) {
    const n = Number(trimmed);
    if (Number.isFinite(n)) return n;
  }
  return text;
}

export interface SourceRows {
  rows: TableRow[];
  /** Rows the file holds, when more than were kept. */
  total: number;
}

/**
 * Rows from a workspace file: a CSV with a header row (matched to columns
 * by key, then by label) or a JSON array of objects. `fileTruncated` means
 * the reader stopped at its size cap. Throws `SpecError`.
 */
export function rowsFromSource(
  path: string,
  text: string,
  columns: TableColumn[],
  fileTruncated = false,
): SourceRows {
  const clean = text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;
  const trimmed = clean.trimStart();
  if (/\.json$/i.test(path) || (!/\.csv$/i.test(path) && trimmed.startsWith("["))) {
    if (fileTruncated) {
      throw new SpecError(`${path} is too large to read whole; use a CSV file for big tables`);
    }
    let data: unknown;
    try {
      data = JSON.parse(clean);
    } catch (e) {
      throw new SpecError(`${path} is not valid JSON: ${e instanceof Error ? e.message : String(e)}`);
    }
    if (!Array.isArray(data)) throw new SpecError(`${path} must hold a JSON list of rows`);
    const kept = data.slice(0, SOURCE_ROW_LIMIT);
    return { rows: parseRows(kept, path, columns, SOURCE_ROW_LIMIT), total: data.length };
  }
  const grid = parseCsv(clean, SOURCE_ROW_LIMIT + 1);
  if (grid.length === 0) return { rows: [], total: 0 };
  const header = grid[0].map((h) => h.trim());
  const indexFor = (col: TableColumn) => {
    const byKey = header.indexOf(col.key);
    return byKey >= 0 ? byKey : header.indexOf(col.label);
  };
  const missing = columns.filter((c) => indexFor(c) < 0).map((c) => c.key);
  if (missing.length === columns.length) {
    throw new SpecError(`${path} has no column named ${missing.map((k) => `"${k}"`).join(", ")}`);
  }
  // A cut-short file ends mid-row: drop the last, possibly partial, row.
  const droppedPartial = fileTruncated && grid.length <= SOURCE_ROW_LIMIT;
  const dataRows = droppedPartial ? grid.slice(1, -1) : grid.slice(1);
  const rows = dataRows.map((cells) => {
    const row: TableRow = {};
    for (const col of columns) {
      const i = indexFor(col);
      const val = i >= 0 ? coerce(cells[i] ?? "") : null;
      if (col.key === "__proto__") {
        Object.defineProperty(row, col.key, {
          value: val,
          enumerable: true,
          writable: true,
          configurable: true,
        });
      } else {
        row[col.key] = val;
      }
    }
    return row;
  });
  // When the file was cut short before hitting SOURCE_ROW_LIMIT, the dropped
  // trailing line is a partial row and we don't know the file's true total;
  // leave `total === rows.length` so only the truncation note shows.
  const total = droppedPartial ? rows.length : Math.max(rows.length, countCsvRows(clean) - 1);
  return { rows, total };
}
