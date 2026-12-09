import type { TFunction } from "i18next";
import type { DashboardMetrics } from "../../../types/metrics";
import { formatTokens } from "../../chat/formatTokens";
import { formatChurn, formatCost, formatCount } from "../../../utils/format";
import { formatPercent } from "./successDetail";
import type { DetailColumn, MetricKey, SplitOption } from "./types";

/** What each tile's modal shows before per-metric data exists: its title,
 *  "split by" choices and table columns. Later tasks give each a loader. */
type SplitKey = "none" | "repository" | "backend" | "model" | "outcome" | "workspace" | "effort";
type ColumnKey =
  | "session"
  | "repository"
  | "models"
  | "turns"
  | "cost_source"
  | "cost"
  | "why"
  | "length"
  | "ended"
  | "started"
  | "commits"
  | "added"
  | "removed"
  | "input"
  | "output"
  | "cached";

export interface MetricDetailConfig {
  titleKey: `metric_${MetricKey}`;
  split: readonly SplitKey[];
  /** Label for the "none" split, when `split` offers it. */
  noneLabelKey?: "detail_success_split_none";
  columns: readonly { key: ColumnKey; numeric?: boolean; format?: (v: string | number) => string }[];
  formatValue: (n: number) => string;
}

const num = (v: string | number) => (typeof v === "number" ? formatCount(v) : v);
const cost = (v: string | number) => (typeof v === "number" ? formatCost(v) : v);
const tokens = (v: string | number) => (typeof v === "number" ? formatTokens(v) : v);

export const METRIC_DETAIL_CONFIGS: Readonly<Record<MetricKey, MetricDetailConfig>> = {
  sessions: {
    titleKey: "metric_sessions",
    split: ["repository", "backend", "model"],
    columns: [
      { key: "session" },
      { key: "repository" },
      { key: "turns", numeric: true, format: num },
      { key: "started" },
    ],
    formatValue: formatCount,
  },
  success: {
    titleKey: "metric_success",
    // What get_metric_detail accepts for success.
    split: ["none", "repository"],
    noneLabelKey: "detail_success_split_none",
    columns: [
      { key: "session" },
      { key: "repository" },
      { key: "why" },
      { key: "turns", numeric: true, format: num },
      // Days are bucketed by start, so a clicked bar lists sessions by it.
      { key: "started" },
      { key: "length", numeric: true },
      { key: "ended" },
    ],
    // Daily values are clean-finish rates in percent.
    formatValue: formatPercent,
  },
  commits: {
    titleKey: "metric_commits",
    split: ["repository", "workspace"],
    columns: [
      { key: "session" },
      { key: "repository" },
      { key: "commits", numeric: true, format: num },
    ],
    formatValue: formatCount,
  },
  churn: {
    titleKey: "metric_churn",
    split: ["repository", "workspace"],
    columns: [
      { key: "session" },
      { key: "repository" },
      { key: "added", numeric: true, format: (v) => (typeof v === "number" ? formatChurn(v, "added") : v) },
      { key: "removed", numeric: true, format: (v) => (typeof v === "number" ? formatChurn(v, "removed") : v) },
    ],
    formatValue: formatCount,
  },
  cost: {
    titleKey: "metric_cost",
    split: ["model", "backend", "repository", "effort"],
    columns: [
      { key: "session" },
      { key: "repository" },
      { key: "models" },
      { key: "turns", numeric: true, format: num },
      { key: "cost_source" },
      { key: "cost", numeric: true, format: cost },
    ],
    formatValue: formatCost,
  },
  tokens: {
    titleKey: "metric_tokens",
    split: ["model", "backend", "repository"],
    columns: [
      { key: "session" },
      { key: "repository" },
      { key: "input", numeric: true, format: tokens },
      { key: "output", numeric: true, format: tokens },
      { key: "cached", numeric: true },
    ],
    formatValue: formatTokens,
  },
};

export function splitOptions(config: MetricDetailConfig, t: TFunction<"dashboard">): SplitOption[] {
  return config.split.map((value) => ({ value, label: t(splitLabelKey(config, value)) }));
}

/** The dashboard string for a split option's label. */
export function splitLabelKey(config: MetricDetailConfig, value: SplitKey) {
  return value === "none" ? (config.noneLabelKey ?? "detail_success_split_none") : (`detail_split_${value}` as const);
}

export function detailColumns(config: MetricDetailConfig, t: TFunction<"dashboard">): DetailColumn[] {
  return config.columns.map((c) => ({ ...c, label: t(`detail_col_${c.key}`) }));
}

/** The tile's current number and context, from the dashboard's metrics,
 *  as the modal header shows them at the dashboard's range. */
export function metricHeadline(
  metric: MetricKey,
  m: DashboardMetrics | null | undefined,
  t: TFunction<"dashboard">,
): { value: string; context: string[] } {
  switch (metric) {
    case "sessions":
      return {
        value: formatCount(m?.sessionsToday ?? 0),
        context: [t("tile_sessions_context", { count: m?.activeSessions ?? 0 })],
      };
    case "success": {
      const pct = Math.round(Math.max(0, Math.min(1, m?.successRate30d ?? 0)) * 100);
      return { value: `${pct}%`, context: [t("tile_success_context")] };
    }
    case "commits": {
      const series = m?.commitsDaily14d ?? [];
      return {
        value: formatCount(m?.commitsToday ?? 0),
        context: [t("detail_context_today", { value: formatCount(series[series.length - 1] ?? 0) })],
      };
    }
    case "churn":
      return {
        value: formatChurn(m?.additions7d ?? 0, "added"),
        context: [t("tile_churn_context", { deletions: formatChurn(m?.deletions7d ?? 0, "removed") })],
      };
    case "cost": {
      const series = m?.costDaily30d ?? [];
      return {
        value: formatCost(m?.cost30dUsd ?? 0),
        context: [t("detail_context_today", { value: formatCost(series[series.length - 1] ?? 0) })],
      };
    }
    case "tokens": {
      const input = m?.totalInputTokens30d ?? 0;
      const output = m?.totalOutputTokens30d ?? 0;
      const cached =
        input + output > 0
          ? t("tile_tokens_cached", { percent: Math.round((m?.cacheHitRate30d ?? 0) * 100) })
          : "";
      return {
        value: formatTokens(input + output),
        context: [t("tile_tokens_context", { input: formatTokens(input), output: formatTokens(output) }) + cached],
      };
    }
  }
}
