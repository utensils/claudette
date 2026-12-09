import type { CellValue, DetailColumn, DetailRow } from "./types";

export function isEmptyCell(value: CellValue): boolean {
  return value == null || (typeof value === "string" && value.trim() === "");
}

/** Columns with at least one value. A column empty in every row is hidden,
 *  never shown as a column of dashes. */
export function visibleColumns(
  columns: readonly DetailColumn[],
  rows: readonly DetailRow[],
): DetailColumn[] {
  return columns.filter((c) => rows.some((r) => !isEmptyCell(r.cells[c.key])));
}

/** Rows for the chart's selected day, or all rows when none is selected. */
export function rowsForDay(rows: readonly DetailRow[], day: string | null): readonly DetailRow[] {
  return day ? rows.filter((r) => r.date === day) : rows;
}

/** Rows matching a filter chip's value, or all rows when none is picked. */
export function rowsForFilter(rows: readonly DetailRow[], filter: string | null): readonly DetailRow[] {
  return filter ? rows.filter((r) => r.filter === filter) : rows;
}

/** A cell's plain text; empty cells are "" (the table draws a dash). */
export function cellText(column: DetailColumn, value: CellValue): string {
  if (isEmptyCell(value)) return "";
  const v = value as string | number;
  return column.format ? column.format(v) : String(v);
}

function csvField(text: string, raw: CellValue): string {
  // Text that a spreadsheet would run as a formula gets a leading quote
  // (numbers stay numbers, so "-5" from a number is left alone).
  const guarded = typeof raw === "string" && /^[=+\-@\t\r]/.test(text) ? `'${text}` : text;
  return /[",\r\n]/.test(guarded) ? `"${guarded.replace(/"/g, '""')}"` : guarded;
}

/** RFC 4180 CSV of the given columns and rows, header first, CRLF lines. */
export function toCsv(columns: readonly DetailColumn[], rows: readonly DetailRow[]): string {
  const header = columns.map((c) => csvField(c.label, c.label)).join(",");
  const body = rows.map((r) =>
    columns.map((c) => csvField(cellText(c, r.cells[c.key]), r.cells[c.key])).join(","),
  );
  return [header, ...body].join("\r\n");
}
