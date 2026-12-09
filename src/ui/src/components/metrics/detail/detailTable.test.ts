import { describe, expect, it } from "vitest";
import { rowsForDay, toCsv, visibleColumns } from "./detailTable";
import type { DetailColumn, DetailRow } from "./types";

const columns: DetailColumn[] = [
  { key: "session", label: "Session" },
  { key: "why", label: "Why" },
  { key: "cost", label: "Cost", numeric: true, format: (v) => `$${v}` },
];

function row(id: string, cells: DetailRow["cells"], date?: string): DetailRow {
  return { id, workspaceId: `w-${id}`, sessionId: `s-${id}`, date, cells };
}

describe("visibleColumns", () => {
  it("hides a column that is empty in every row", () => {
    const rows = [row("a", { session: "A", why: null, cost: 1 }), row("b", { session: "B", why: " ", cost: 2 })];
    expect(visibleColumns(columns, rows).map((c) => c.key)).toEqual(["session", "cost"]);
  });

  it("keeps a column with one value, and zero counts as a value", () => {
    const rows = [row("a", { session: "A", why: "Error", cost: 0 }), row("b", { session: "B" })];
    expect(visibleColumns(columns, rows).map((c) => c.key)).toEqual(["session", "why", "cost"]);
  });
});

describe("rowsForDay", () => {
  it("filters to the selected day and returns every row without one", () => {
    const rows = [row("a", {}, "2026-12-01"), row("b", {}, "2026-12-02")];
    expect(rowsForDay(rows, "2026-12-02").map((r) => r.id)).toEqual(["b"]);
    expect(rowsForDay(rows, null)).toHaveLength(2);
  });
});

describe("toCsv", () => {
  it("writes a header and formatted rows, quoting commas, quotes and newlines", () => {
    const rows = [row("a", { session: 'Fix "auth", again', why: "line1\nline2", cost: 3 }), row("b", { session: "B" })];
    expect(toCsv(columns, rows)).toBe(
      'Session,Why,Cost\r\n"Fix ""auth"", again","line1\nline2",$3\r\nB,,',
    );
  });

  it("defuses text a spreadsheet would run as a formula, but not numbers", () => {
    const cols: DetailColumn[] = [{ key: "session", label: "Session" }, { key: "n", label: "N" }];
    expect(toCsv(cols, [row("a", { session: "=SUM(A1)", n: -5 })])).toBe("Session,N\r\n'=SUM(A1),-5");
  });
});
