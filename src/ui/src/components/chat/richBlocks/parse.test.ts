import { describe, expect, it } from "vitest";
import { LIMITS, parseRichBlock } from "./parse";
import { sourcePathProblem } from "./sourcePath";
import { niceScale, slotAt, visibleLabelIndices } from "./chartGeometry";
import { cellTone, nextSort, rowsFromSource, sortRows, toCsv } from "./tableData";
import { canonicalStatus, statusGlyph } from "./statusState";
import { chartCsv, metricsMarkdown, statusMarkdown } from "./copyText";
import { formatNumber, formatSigned, withUnit } from "./format";
import type { ChartSpec, TableColumn } from "./types";

function errorOf(kind: Parameters<typeof parseRichBlock>[0], value: unknown): string {
  const result = parseRichBlock(kind, typeof value === "string" ? value : JSON.stringify(value));
  if (result.ok) throw new Error("expected a parse error");
  return result.error;
}

function specOf(kind: Parameters<typeof parseRichBlock>[0], value: unknown) {
  const result = parseRichBlock(kind, JSON.stringify(value));
  if (!result.ok) throw new Error(result.error);
  return result.spec;
}

const CHART = {
  type: "bar",
  title: "CI got slower",
  x: ["Mon", "Tue", "Wed"],
  series: [{ name: "Median", values: [7, 7.5, 8.7], unit: "m" }],
  highlight: { x: "Wed", label: "8m 42s today" },
};

describe("parseRichBlock: JSON", () => {
  it("reports invalid JSON", () => {
    expect(errorOf("chart", "{ not json")).toMatch(/^Not valid JSON/);
  });
});

describe("parseRichBlock: metrics", () => {
  it("accepts a bare list and the items form", () => {
    const list = specOf("metrics", [{ label: "Pass rate", value: "96%", delta: "−2 pts", tone: "worse", series: [1, 2] }]);
    expect(list).toEqual({
      kind: "metrics",
      caption: undefined,
      items: [{ label: "Pass rate", value: "96%", delta: "−2 pts", tone: "worse", series: [1, 2] }],
    });
    const wrapped = specOf("metrics", { caption: "CI health", items: [{ label: "Flaky", value: 7 }] });
    expect(wrapped).toMatchObject({ caption: "CI health", items: [{ value: "7", tone: "neutral" }] });
  });

  it("names the failing field", () => {
    expect(errorOf("metrics", [])).toBe("items has 0 entries, expected at least 1");
    expect(errorOf("metrics", Array(5).fill({ label: "a", value: 1 }))).toBe(
      `items has 5 entries, the most is ${LIMITS.metricTiles}`,
    );
    expect(errorOf("metrics", [{ value: 1 }])).toBe("items[0].label is missing, expected text");
    expect(errorOf("metrics", [{ label: "a", value: {} }])).toBe(
      "items[0].value is an object, expected text or a number",
    );
    expect(errorOf("metrics", [{ label: "a", value: 1, tone: "good" }])).toBe(
      'items[0].tone is "good", expected one of "better", "worse", "neutral"',
    );
    expect(errorOf("metrics", [{ label: "a", value: 1, series: [1, "x"] }])).toBe(
      'items[0].series[1] is "x", expected a number',
    );
    expect(errorOf("metrics", "42")).toBe("the block is 42, expected an object");
  });
});

describe("parseRichBlock: chart", () => {
  it("accepts a valid chart and resolves the highlight", () => {
    const spec = specOf("chart", CHART) as ChartSpec;
    expect(spec.type).toBe("bar");
    expect(spec.highlight).toEqual({ index: 2, label: "8m 42s today" });
    expect(spec.series[0].unit).toBe("m");
  });

  it("matches numeric x values against the highlight", () => {
    const spec = specOf("chart", { ...CHART, x: [1, 2, 3], highlight: { x: 2 } }) as ChartSpec;
    expect(spec.x).toEqual(["1", "2", "3"]);
    expect(spec.highlight?.index).toBe(1);
  });

  it("names the failing field", () => {
    expect(
      errorOf("chart", { ...CHART, series: [{ name: "a", values: [1, 2, "n/a"] }] }),
    ).toBe('series[0].values[2] is "n/a", expected a number');
    expect(errorOf("chart", { ...CHART, type: "pie" })).toBe('type is "pie", expected one of "bar", "line"');
    expect(errorOf("chart", { ...CHART, series: [{ name: "a", values: [1] }] })).toBe(
      "series[0].values has 1 values, expected 3 (one per x)",
    );
    expect(errorOf("chart", { ...CHART, highlight: { x: "Sun" } })).toBe(
      'highlight.x is "Sun", expected one of the x values',
    );
    const four = Array(4).fill({ name: "a", values: [1, 2, 3] });
    expect(errorOf("chart", { ...CHART, series: four })).toBe("series has 4 entries, the most is 3");
    expect(errorOf("chart", { ...CHART, x: undefined })).toBe("x is missing, expected a list");
  });

  it("caps the number of points", () => {
    const x = Array.from({ length: 201 }, (_, i) => i);
    const values = x.map(() => 1);
    expect(
      errorOf("chart", { type: "line", x, series: [{ name: "a", values }, { name: "b", values }] }),
    ).toBe(`series has 402 points in all, the most is ${LIMITS.chartPoints}`);
  });
});

describe("parseRichBlock: table", () => {
  const columns = [
    { key: "test", label: "Test", mono: true },
    { key: "p50", label: "p50", unit: "s" },
    { key: "change", label: "Change", unit: "s", tone: "lower-is-better" },
  ];

  it("accepts inline rows", () => {
    const spec = specOf("table", {
      columns,
      rows: [{ test: "a", p50: 1, change: -0.3 }],
      sort: { key: "p50", dir: "desc" },
      limit: 5,
    });
    expect(spec).toMatchObject({
      kind: "table",
      rows: [{ test: "a", p50: 1, change: -0.3 }],
      sort: { key: "p50", dir: "desc" },
      limit: 5,
    });
  });

  it("accepts a workspace-relative source and trims surrounding spaces", () => {
    expect(specOf("table", { columns, source: " target/ci-timings.csv " })).toMatchObject({
      source: "target/ci-timings.csv",
      rows: undefined,
    });
  });

  it("handles columns named after Object.prototype properties without leaking", () => {
    const protoCols = [{ key: "toString" }, { key: "constructor" }];
    const spec = specOf("table", { columns: protoCols, rows: [{}, { toString: "ok" }] });
    expect(spec).toMatchObject({
      rows: [
        { toString: null, constructor: null },
        { toString: "ok", constructor: null },
      ],
    });
  });

  it("rejects unsafe source paths", () => {
    expect(errorOf("table", { columns, source: "/etc/passwd" })).toBe(
      "source is absolute; use a path relative to the workspace",
    );
    expect(errorOf("table", { columns, source: "../secrets.csv" })).toBe(
      'source leaves the workspace ("..")',
    );
    expect(errorOf("table", { columns, source: "https://example.com/a.csv" })).toBe(
      "source is a URL; use a path inside the workspace",
    );
  });

  it("names the failing field", () => {
    expect(errorOf("table", { columns, rows: [{ test: "a", p50: [1] }] })).toBe(
      "rows[0].p50 is a list, expected text, a number, true/false or null",
    );
    expect(errorOf("table", { columns, rows: [], source: "a.csv" })).toBe("give rows or source, not both");
    expect(errorOf("table", { columns })).toBe("rows is missing, expected a list");
    expect(errorOf("table", { columns, rows: [], sort: { key: "nope" } })).toBe(
      'sort.key is "nope", expected one of the column keys',
    );
    expect(errorOf("table", { columns, rows: [], limit: 0 })).toBe("limit is 0, expected a whole number above 0");
    expect(errorOf("table", { columns: [{ key: "a" }, { key: "a" }], rows: [] })).toBe(
      'columns[1].key "a" is used twice',
    );
    expect(errorOf("table", { columns: [{ key: "a", tone: "up" }], rows: [] })).toBe(
      'columns[0].tone is "up", expected one of "higher-is-better", "lower-is-better"',
    );
  });

  it("caps inline rows", () => {
    const rows = Array.from({ length: LIMITS.tableRows + 1 }, () => ({ test: "a" }));
    expect(errorOf("table", { columns, rows })).toBe(`rows has 501 entries, the most is ${LIMITS.tableRows}`);
  });
});

describe("parseRichBlock: status", () => {
  it("accepts items and keeps unknown states", () => {
    const spec = specOf("status", { caption: "CI jobs", items: [{ name: "lint", state: "Done", meta: "48s" }, { name: "x", state: "weird" }] });
    expect(spec).toMatchObject({
      caption: "CI jobs",
      items: [{ name: "lint", state: "done", meta: "48s" }, { name: "x", state: "weird" }],
    });
  });

  it("names the failing field", () => {
    expect(errorOf("status", { items: [{ name: "lint" }] })).toBe("items[0].state is missing, expected text");
  });
});

describe("sourcePathProblem", () => {
  it.each([
    ["data/a.csv", null],
    ["./a.json", null],
    ["C:\\a.csv", "is absolute; use a path relative to the workspace"],
    ["~/a.csv", "is absolute; use a path relative to the workspace"],
    ["a/../../b.csv", 'leaves the workspace ("..")'],
    ["a\\..\\b.csv", 'leaves the workspace ("..")'],
    ["file:///a.csv", "is a URL; use a path inside the workspace"],
    ["a\0.csv", "contains an invalid character"],
    ["  ", "is empty"],
  ])("%s", (path, expected) => {
    expect(sourcePathProblem(path)).toBe(expected);
  });
});

describe("chart geometry", () => {
  it("builds a nice scale that includes zero without float drift", () => {
    expect(niceScale([6.9, 8.7])).toEqual({ min: 0, max: 10, ticks: [0, 5, 10] });
    expect(niceScale([-3, 4]).ticks).toEqual([-5, 0, 5]);
    expect(niceScale([0, 0])).toMatchObject({ min: 0, max: 1 });
    const dec = niceScale([-0.6, 0.2]);
    expect(dec.ticks).toContain(0);
    expect(dec.ticks.some((v) => Object.is(v, -0))).toBe(false);
    expect(dec.ticks.every((v) => Math.abs(v) === 0 || Math.abs(v) >= 0.05)).toBe(true);
  });

  it("thins x labels from the end so the latest one always shows", () => {
    const labels = Array.from({ length: 14 }, (_, i) => `Nov ${i + 10}`);
    const shown = visibleLabelIndices(labels, 300);
    expect(shown[shown.length - 1]).toBe(13);
    expect(shown.length).toBeLessThan(14);
    expect(visibleLabelIndices(["a", "b", "c"], 600)).toEqual([0, 1, 2]);
  });

  it("maps a pointer offset to a slot", () => {
    expect(slotAt(0, 100, 4, "bar")).toBe(0);
    expect(slotAt(99, 100, 4, "bar")).toBe(3);
    expect(slotAt(60, 100, 3, "line")).toBe(1);
  });
});

describe("table data", () => {
  const rows = [
    { name: "b", n: 2 },
    { name: "a", n: null },
    { name: "c", n: 10 },
  ];

  it("sorts numbers numerically with empties last", () => {
    expect(sortRows(rows, { key: "n", dir: "desc" }).map((r) => r.name)).toEqual(["c", "b", "a"]);
    expect(sortRows(rows, { key: "n", dir: "asc" }).map((r) => r.name)).toEqual(["b", "c", "a"]);
    expect(sortRows(rows, { key: "name", dir: "asc" }).map((r) => r.name)).toEqual(["a", "b", "c"]);
  });

  it("flips the direction on the same column", () => {
    expect(nextSort(undefined, "n", true)).toEqual({ key: "n", dir: "desc" });
    expect(nextSort(undefined, "name", false)).toEqual({ key: "name", dir: "asc" });
    expect(nextSort({ key: "n", dir: "desc" }, "n", true)).toEqual({ key: "n", dir: "asc" });
  });

  it("writes CSV with escaping and units in the header", () => {
    const columns: TableColumn[] = [{ key: "name", label: "Name" }, { key: "n", label: "N", unit: "s" }];
    expect(toCsv(columns, [{ name: 'a, "b"', n: 1 }, { name: "c", n: null }])).toBe(
      'Name,N (s)\n"a, ""b""",1\nc,',
    );
  });

  it("colours change cells by declared tone", () => {
    expect(cellTone(1, "higher-is-better")).toBe("good");
    expect(cellTone(1, "lower-is-better")).toBe("bad");
    expect(cellTone(-1, "lower-is-better")).toBe("good");
    expect(cellTone(0, "lower-is-better")).toBeNull();
    expect(cellTone(1, undefined)).toBeNull();
  });

  it("reads CSV and JSON sources", () => {
    const columns: TableColumn[] = [{ key: "test", label: "Test" }, { key: "p50", label: "p50" }];
    expect(rowsFromSource("a.csv", "test,p50\nx,1.5\ny,\n", columns)).toEqual({
      rows: [{ test: "x", p50: 1.5 }, { test: "y", p50: null }],
      total: 2,
    });
    expect(rowsFromSource("a.json", '[{"test":"x","p50":2}]', columns)).toEqual({
      rows: [{ test: "x", p50: 2 }],
      total: 1,
    });
    expect(() => rowsFromSource("a.csv", "foo,bar\n1,2", columns)).toThrow(/no column named/);
    expect(rowsFromSource("a.csv", "test,p50\nx,1\ny,2", columns, true)).toEqual({
      rows: [{ test: "x", p50: 1 }],
      total: 1,
    });
    expect(rowsFromSource("bom.csv", "\uFEFFtest,p50\nx,1.5\n", columns)).toEqual({
      rows: [{ test: "x", p50: 1.5 }],
      total: 1,
    });
    expect(rowsFromSource("bom.json", '\uFEFF[{"test":"x","p50":2}]', columns)).toEqual({
      rows: [{ test: "x", p50: 2 }],
      total: 1,
    });
    expect(rowsFromSource("bracket.csv", "[tag],p50\n[a],1\n", [{ key: "[tag]", label: "[tag]" }, { key: "p50", label: "p50" }])).toEqual({
      rows: [{ "[tag]": "[a]", p50: 1 }],
      total: 1,
    });
    expect(rowsFromSource("overflow.csv", "test,p50\nbig,1e999\n", columns).rows).toEqual([
      { test: "big", p50: "1e999" },
    ]);
    expect(() => rowsFromSource("a.json", '[{"test":"x"', columns, true)).toThrow(/too large to read whole/);
    expect(() => rowsFromSource("a.json", "{}", columns)).toThrow(/JSON list/);
  });
});

describe("status states", () => {
  it("maps aliases onto AgentStatus glyphs", () => {
    expect(statusGlyph("done")).toBe("done");
    expect(statusGlyph("failed")).toBe("stopped");
    expect(statusGlyph("running")).toBe("running");
    expect(statusGlyph("queued")).toBe("idle");
    expect(statusGlyph("needs-you")).toBe("needs-you");
    expect(statusGlyph("skipped")).toBe("sleeping");
    expect(statusGlyph("whatever")).toBe("idle");
    expect(statusGlyph("toString")).toBe("idle");
    expect(statusGlyph("constructor")).toBe("idle");
    expect(canonicalStatus("passed")).toBe("done");
    expect(canonicalStatus("whatever")).toBeNull();
    expect(canonicalStatus("toString")).toBeNull();
  });
});

describe("copy text and formatting", () => {
  it("copies chart data as CSV", () => {
    const spec = specOf("chart", CHART) as ChartSpec;
    expect(chartCsv(spec)).toBe("x,Median (m)\nMon,7\nTue,7.5\nWed,8.7");
  });

  it("copies metrics and status as Markdown lists", () => {
    expect(metricsMarkdown({ kind: "metrics", items: [{ label: "A", value: "1", delta: "+1", tone: "better" }] })).toBe(
      "- A: 1 (+1)",
    );
    expect(statusMarkdown({ kind: "status", items: [{ name: "lint", state: "done", meta: "48s" }] })).toBe(
      "- lint: done · 48s",
    );
  });

  it("formats numbers with real minus signs, small decimals and units", () => {
    expect(formatNumber(-1234.567)).toBe("−1,234.57");
    expect(formatNumber(-0)).toBe("0");
    expect(formatNumber(0.0025)).toBe("0.0025");
    expect(formatNumber(-0.001)).toBe("−0.001");
    expect(formatSigned(0.4)).toBe("+0.4");
    expect(formatSigned(0)).toBe("0");
    expect(formatSigned(-0)).toBe("0");
    expect(withUnit("41.2", "s")).toBe("41.2s");
    expect(withUnit("8.7", "min")).toBe("8.7 min");
  });
});
