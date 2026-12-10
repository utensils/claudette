import type { TFunction } from "i18next";
import type { FailedSessionRow, SuccessCounts, SuccessDetail } from "../../../types/metrics";
import { formatCount, formatElapsedCompact } from "../../../utils/format";
import type { StackDay, StackSeries } from "../primitives/stackedDaily";
import { ShareList } from "./DetailSections";
import { localDate, mergeRemovedRepos, repoSeriesKey, rowTarget, splitKeysByTotal } from "./sessionRows";
import type { DetailRow, MetricDetailData } from "./types";

const RATE_KEY = "rate";

/** Clean finishes over ended sessions; 0 when nothing ended. */
export function successRate(c: SuccessCounts): number {
  return c.ended > 0 ? c.completedOk / c.ended : 0;
}

/** A rate in [0, 1] as a whole percentage ("67%"). */
export function formatRate(rate: number): string {
  const r = Number.isFinite(rate) ? Math.max(0, Math.min(1, rate)) : 0;
  return `${Math.round(r * 100)}%`;
}

/** The chart's daily values are percentages: "67%". */
export function formatPercent(n: number): string {
  return formatRate(n / 100);
}

/** The end reasons Claudette names; any other reason shows as stored. */
const REASON_KEYS = {
  error: "detail_success_reason_error",
  stopped: "detail_success_reason_stopped",
  no_reply: "detail_success_reason_no_reply",
  limit: "detail_success_reason_limit",
  rolled_back: "detail_success_reason_rolled_back",
  interrupted: "detail_success_reason_interrupted",
} as const;

export function reasonLabel(reason: string, t: TFunction<"dashboard">): string {
  const key = REASON_KEYS[reason as keyof typeof REASON_KEYS];
  return key ? t(key) : reason;
}

/** Whether the Why column, reason chips and breakdown have anything to show:
 *  until sessions record an end reason, every row's is null. */
export function hasEndReasons(rows: readonly FailedSessionRow[]): boolean {
  return rows.some((r) => r.endReason != null && r.endReason !== "");
}

function failedRow(
  r: FailedSessionRow,
  withReasons: boolean,
  t: TFunction<"dashboard">,
  formatInstant: (iso: string) => string,
): DetailRow {
  const target = rowTarget(r, {
    deleted: t("detail_success_hint_deleted"),
    unlinked: t("detail_success_hint_unlinked"),
  });
  const lengthSecs = r.endedAt ? (Date.parse(r.endedAt) - Date.parse(r.startedAt)) / 1000 : NaN;
  return {
    id: r.agentSessionId,
    ...target,
    date: localDate(r.startedAt),
    filter: withReasons && r.endReason ? r.endReason : undefined,
    cells: {
      session: r.workspaceName ?? t("detail_success_workspace_deleted"),
      repository: r.repositoryName ?? t("detail_success_repo_removed"),
      why: withReasons && r.endReason ? reasonLabel(r.endReason, t) : null,
      turns: r.turnCount,
      started: formatInstant(r.startedAt),
      length: Number.isFinite(lengthSecs) ? formatElapsedCompact(lengthSecs) : null,
      ended: r.endedAt ? formatInstant(r.endedAt) : null,
    },
  };
}

/**
 * The Success modal's chart, list and sections from `get_metric_detail`.
 * Bars are each day's clean-finish rate in percent. Split by repository,
 * each repo's segment is its clean finishes over the day's ended sessions,
 * so the stack still adds up to the day's rate and the average line fits.
 * Every removed repository is pooled into one "Removed repository". A day
 * where sessions ended but none finished cleanly is marked as recorded.
 */
export function successDetailData(
  d: SuccessDetail,
  split: string,
  t: TFunction<"dashboard">,
  formatInstant: (iso: string) => string,
): MetricDetailData {
  const byRepo = split === "repository";
  const repos = mergeRemovedRepos(d.repositories, (a, b) => {
    const completedOk = a.completedOk + b.completedOk;
    const ended = a.ended + b.ended;
    return { completedOk, ended, rate: ended > 0 ? completedOk / ended : 0 };
  });
  const keyOf = repoSeriesKey(d.repositories);
  const repoName = new Map(repos.map((r) => [r.repositoryId, r.name]));
  const repoLabel = (key: string) => repoName.get(key) ?? t("detail_success_repo_removed");

  let series: StackSeries[];
  let days: StackDay[];
  let legendTotals: Record<string, string>;
  if (byRepo) {
    const keys = splitKeysByTotal(d.daily, (c) => c.ended, keyOf);
    series = keys.map((key) => ({ key, label: repoLabel(key) }));
    days = d.daily.map((p) => {
      const values: Record<string, number> = {};
      if (p.value.ended > 0) {
        for (const [id, c] of Object.entries(p.splits)) {
          const key = keyOf(id);
          values[key] = (values[key] ?? 0) + (c.completedOk / p.value.ended) * 100;
        }
      }
      return { date: p.date, values, recorded: p.value.ended > 0 };
    });
    const repoRate = new Map(repos.map((r) => [r.repositoryId, successRate(r.value)]));
    legendTotals = Object.fromEntries(keys.map((k) => [k, formatRate(repoRate.get(k) ?? 0)]));
  } else {
    series = [{ key: RATE_KEY, label: t("detail_success_series_rate") }];
    days = d.daily.map((p) => {
      const values: Record<string, number> = {};
      if (p.value.ended > 0) values[RATE_KEY] = successRate(p.value) * 100;
      return { date: p.date, values, recorded: p.value.ended > 0 };
    });
    legendTotals = { [RATE_KEY]: formatRate(successRate(d.average)) };
  }

  const avg = successRate(d.average);
  const context = [
    t("detail_success_context_ended", {
      clean: formatCount(d.average.completedOk),
      ended: formatCount(d.average.ended),
    }),
  ];
  if (d.runningCount > 0) {
    context.push(t("detail_success_context_running", { count: formatCount(d.runningCount) }));
  }

  const failed = d.failedSessions.rows;
  const withReasons = hasEndReasons(failed);
  const rows = failed.map((r) => failedRow(r, withReasons, t, formatInstant));

  let filters: MetricDetailData["filters"];
  if (withReasons) {
    const counts = new Map<string, number>();
    for (const r of failed) if (r.endReason) counts.set(r.endReason, (counts.get(r.endReason) ?? 0) + 1);
    filters = {
      label: t("detail_success_filter_label"),
      allLabel: t("detail_success_filter_all"),
      options: [...counts.entries()].map(([value, count]) => ({ value, label: reasonLabel(value, t), count })),
    };
  }

  const reasonTotal = d.reasons.reduce((sum, r) => sum + r.count, 0);
  const beforeTable =
    withReasons && d.reasons.length > 0 ? (
      <ShareList
        testId="success-reasons"
        title={t("detail_success_reasons_title")}
        items={d.reasons.map((r) => ({
          key: r.reason,
          label: reasonLabel(r.reason, t),
          value: formatCount(r.count),
          share: reasonTotal > 0 ? r.count / reasonTotal : 0,
        }))}
      />
    ) : undefined;

  const afterTable =
    repos.length > 0 ? (
      <ShareList
        testId="success-repos"
        title={t("detail_success_repos_title")}
        items={repos.map((r) => ({
          key: r.repositoryId,
          label: repoLabel(r.repositoryId),
          value: t("detail_success_repo_rate", {
            rate: formatRate(successRate(r.value)),
            clean: formatCount(r.value.completedOk),
            ended: formatCount(r.value.ended),
          }),
          share: successRate(r.value),
        }))}
      />
    ) : undefined;

  return {
    value: formatRate(avg),
    context,
    series,
    days,
    average:
      d.average.ended > 0
        ? { value: avg * 100, label: t("detail_success_average", { value: formatRate(avg) }) }
        : undefined,
    legendTotals,
    // Rates are drawn on a 0-100% scale, not stretched to the tallest day.
    chartMax: 100,
    rows,
    rowTotal: d.failedSessions.total,
    rowsCappedNote: t("detail_success_rows_capped", {
      shown: failed.length,
      total: d.failedSessions.total,
    }),
    tableTitle: t("detail_success_table_title"),
    filters,
    beforeTable,
    afterTable,
  };
}
