import { toCsv } from "./tableData";
import type { ChartSpec, MetricsSpec, StatusSpec, TableColumn } from "./types";

/** A chart's data as CSV: one row per x, one column per series. */
export function chartCsv(spec: ChartSpec): string {
  const columns: TableColumn[] = [
    { key: "x", label: "x" },
    ...spec.series.map((s, i) => ({ key: `s${i}`, label: s.name, unit: s.unit })),
  ];
  const rows = spec.x.map((x, xi) => {
    const row: Record<string, string | number> = { x };
    spec.series.forEach((s, i) => {
      row[`s${i}`] = s.values[xi];
    });
    return row;
  });
  return toCsv(columns, rows);
}

/** Metric tiles as a Markdown list. */
export function metricsMarkdown(spec: MetricsSpec): string {
  return spec.items
    .map((m) => `- ${m.label}: ${m.value}${m.delta ? ` (${m.delta})` : ""}`)
    .join("\n");
}

/** Status rows as a Markdown list. */
export function statusMarkdown(spec: StatusSpec): string {
  return spec.items
    .map((s) => `- ${s.name}: ${s.state}${s.meta ? ` · ${s.meta}` : ""}`)
    .join("\n");
}
