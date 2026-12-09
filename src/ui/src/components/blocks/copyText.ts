import { toCsv } from "./tableData";
import type { ChartSpec, ChoiceSpec, DecisionSpec, MetricsSpec, StatusSpec, TableColumn } from "./types";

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

/** A decision record as Markdown. `t` supplies the field names. */
export function decisionMarkdown(
  spec: DecisionSpec,
  t: (key: string) => string,
): string {
  const lines = [
    `- ${t("rich_block_decision_decided")}: ${spec.decided}`,
    `- ${t("rich_block_decision_because")}: ${spec.because}`,
  ];
  if (spec.rejected.length > 0) {
    lines.push(`- ${t("rich_block_decision_rejected")}: ${spec.rejected.join("; ")}`);
  }
  if (spec.revisitIf) lines.push(`- ${t("rich_block_decision_revisit_if")}: ${spec.revisitIf}`);
  return lines.join("\n");
}

/** A choice's options as a Markdown table. */
export function choiceMarkdown(spec: ChoiceSpec): string {
  const esc = (s: string) => s.replace(/\|/g, "\\|");
  const head = ["", ...spec.options.map((o) => `${o.id} · ${o.name}`)].map(esc);
  const rows = spec.criteria.map((c, ci) => [c, ...spec.options.map((o) => o.cells[ci])].map(esc));
  const line = (cells: string[]) => `| ${cells.join(" | ")} |`;
  return [line(head), line(head.map(() => "---")), ...rows.map(line)].join("\n");
}

/** Code lines as plain text. */
export function codeText(lines: Array<{ text: string }>): string {
  return lines.map((l) => l.text).join("\n");
}
