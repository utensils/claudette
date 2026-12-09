import type { TFunction } from "i18next";
import type { CostDetail, CostSource, UsageSessionRow } from "../../../types/metrics";
import { formatCost } from "../../../utils/format";
import type { StackDay, StackSeries } from "../primitives/stackedDaily";
import { DetailNote, ShareList } from "./DetailSections";
import { mergeRemovedRepos, repoSeriesKey, rowTarget, splitKeysByTotal } from "./sessionRows";
import type { DetailRow, MetricDetailData } from "./types";

/** The series for spend the split can't place: turns from before per-turn
 *  usage was recorded, deleted workspaces, or a blank split key. */
export const UNSPLIT_KEY = "__unsplit__";

/** Float noise from subtracting split values (0.3 - 0.1 - 0.2), not spend.
 *  Real sub-cent spend is kept; it's rounded only when displayed. */
const EPSILON = 1e-6;

const SOURCE_KEYS = {
  reported: "detail_cost_source_reported",
  estimated: "detail_cost_source_estimated",
  mixed: "detail_cost_source_mixed",
} as const;

function sourceLabel(source: CostSource, t: TFunction<"dashboard">): string | null {
  return source === "none" ? null : t(SOURCE_KEYS[source]);
}

function costRow(r: UsageSessionRow, t: TFunction<"dashboard">): DetailRow {
  return {
    id: r.agentSessionId,
    ...rowTarget(r, { deleted: t("detail_cost_hint_deleted"), unlinked: t("detail_cost_hint_unlinked") }),
    date: r.day ?? undefined,
    cells: {
      session: r.workspaceName ?? t("detail_cost_workspace_deleted"),
      repository: r.repositoryName ?? t("detail_cost_repo_removed"),
      models: r.models.length > 0 ? r.models.join(", ") : null,
      turns: r.turnCount,
      cost_source: sourceLabel(r.costSource, t),
      cost: r.costUsd,
    },
  };
}

const percent = (share: number) => `${Math.round(Math.max(0, Math.min(1, share)) * 100)}%`;

/**
 * The Cost modal's chart, list and sections from a `CostDetail`. Each day
 * stacks by the split; whatever the split doesn't cover (the day's value
 * minus its split values, plus a blank key) is one labelled series, "No
 * model recorded" when splitting by model.
 */
export function costDetailData(
  d: CostDetail,
  split: string,
  t: TFunction<"dashboard">,
  formatDate: (date: string) => string,
): MetricDetailData {
  const repos = mergeRemovedRepos(d.repositories, (a, b) => a + b);
  const repoName = new Map(repos.map((r) => [r.repositoryId, r.name]));
  // Split by repository, every removed repository is one series. The blank
  // key is spend the split doesn't cover and stays apart.
  const repoKey = repoSeriesKey(d.repositories);
  const keyOf = (key: string) => (split === "repository" && key !== "" ? repoKey(key) : key);
  const keys = splitKeysByTotal(d.daily, (v) => v, keyOf).filter((k) => k !== "");
  const label = (key: string) =>
    split === "repository" ? (repoName.get(key) ?? t("detail_cost_repo_removed")) : key;

  let unsplitSeen = false;
  const days: StackDay[] = d.daily.map((p) => {
    const values: Record<string, number> = {};
    let placed = 0;
    for (const [raw, v] of Object.entries(p.splits)) {
      const key = keyOf(raw);
      if (key !== "" && typeof v === "number" && v > 0) {
        values[key] = (values[key] ?? 0) + v;
        placed += v;
      }
    }
    const rest = Math.max(0, p.value - placed);
    if (rest > EPSILON) {
      values[UNSPLIT_KEY] = rest;
      unsplitSeen = true;
    }
    return { date: p.date, values };
  });

  const series: StackSeries[] = keys.map((key) => ({ key, label: label(key) }));
  if (unsplitSeen) {
    series.push({
      key: UNSPLIT_KEY,
      label: split === "model" ? t("detail_cost_series_no_model") : t("detail_cost_series_unrecorded"),
    });
  }

  const avg = d.daily.length > 0 ? d.totalUsd / d.daily.length : 0;
  const averageLabel = t("detail_cost_average", { value: formatCost(avg) });
  const today = d.daily[d.daily.length - 1]?.value ?? 0;

  const noteLines: string[] = [];
  if (d.totalUsd > 0) {
    noteLines.push(
      t("detail_cost_note_sources", {
        reported: percent(d.reportedShare),
        estimated: percent(d.estimatedShare),
      }),
    );
  }
  if (d.noModelUsd > EPSILON) {
    noteLines.push(
      d.firstTurnUsageDate
        ? t("detail_cost_note_no_model", {
            amount: formatCost(d.noModelUsd),
            date: formatDate(d.firstTurnUsageDate),
          })
        : t("detail_cost_note_no_model_undated", { amount: formatCost(d.noModelUsd) }),
    );
  }

  const afterTable = (
    <>
      {repos.length > 0 && (
        <ShareList
          testId="cost-repos"
          title={t("detail_cost_repos_title")}
          items={repos.map((r) => ({
            key: r.repositoryId,
            label: r.name ?? t("detail_cost_repo_removed"),
            value: `${formatCost(r.value)} · ${percent(r.share)}`,
            share: r.share,
          }))}
        />
      )}
      {noteLines.length > 0 && (
        <DetailNote testId="cost-note" title={t("detail_cost_note_title")} lines={noteLines} />
      )}
    </>
  );

  return {
    value: formatCost(d.totalUsd),
    context: [t("detail_context_today", { value: formatCost(today) }), ...(d.daily.length > 0 ? [averageLabel] : [])],
    series,
    days,
    marker: d.firstTurnUsageDate ? { date: d.firstTurnUsageDate, label: t("detail_cost_marker") } : undefined,
    average: d.daily.length > 0 ? { value: avg, label: averageLabel } : undefined,
    rows: d.topSessions.rows.map((r) => costRow(r, t)),
    rowTotal: d.topSessions.total,
    rowsCappedNote: t("detail_cost_rows_capped", {
      shown: d.topSessions.rows.length,
      total: d.topSessions.total,
    }),
    tableTitle: t("detail_cost_table_title"),
    afterTable,
  };
}
