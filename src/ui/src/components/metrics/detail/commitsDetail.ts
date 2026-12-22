import type { TFunction } from "i18next";
import type {
  ChurnCounts,
  ChurnDetail,
  CommitSessionRow,
  CommitsDetail,
  DailyPoint,
  RepoSplit,
  WorkspaceLabel,
} from "../../../types/metrics";
import { formatChurn, formatCount } from "../../../utils/format";
import type { StackDay, StackSeries } from "../primitives/stackedDaily";
import { repoSeriesKey, rowTarget } from "./sessionRows";
import { splitStack, totalStack } from "./splitSeries";
import type { DetailRow, MetricDetailData } from "./types";

const COMMITS_KEY = "commits";
const ADDED_KEY = "added";
const REMOVED_KEY = "removed";

function sessionRow(r: CommitSessionRow, t: TFunction<"dashboard">): DetailRow {
  return {
    // A session can commit on several days and in no recorded session.
    id: `${r.workspaceId}|${r.agentSessionId ?? ""}|${r.day}|${r.workspaceDeleted ? 1 : 0}`,
    ...rowTarget(r, { deleted: t("detail_hint_deleted"), unlinked: t("detail_hint_unlinked") }),
    date: r.day,
    cells: {
      session: r.workspaceName ?? t("detail_workspace_deleted"),
      repository: r.repositoryName ?? t("detail_repo_removed"),
      commits: r.commits,
      added: r.additions,
      removed: r.deletions,
    },
  };
}

/** The chart split by repository or workspace, or `null` when unsplit. */
function splitBy<T>(
  daily: readonly DailyPoint<T>[],
  size: (v: T) => number,
  split: string,
  repositories: readonly RepoSplit<T>[],
  workspaces: readonly WorkspaceLabel[] | undefined,
  t: TFunction<"dashboard">,
): { series: StackSeries[]; days: StackDay[] } | null {
  const common = { unplaced: t("detail_series_unattributed"), other: t("detail_series_other") };
  if (split === "repository") {
    const repoName = new Map(repositories.map((r) => [r.repositoryId, r.name]));
    return splitStack(
      daily,
      size,
      { ...common, label: (key) => repoName.get(key) ?? t("detail_repo_removed") },
      repoSeriesKey(repositories),
    );
  }
  if (split === "workspace") {
    const wsName = new Map((workspaces ?? []).map((w) => [w.workspaceId, w.name]));
    return splitStack(daily, size, {
      ...common,
      label: (key) => wsName.get(key) ?? t("detail_workspace_deleted"),
    });
  }
  return null;
}

function listData(
  sessions: CommitsDetail["sessions"],
  t: TFunction<"dashboard">,
  cappedKey: "detail_commits_rows_capped" | "detail_churn_rows_capped",
): Pick<MetricDetailData, "rows" | "rowTotal" | "rowsCappedNote"> {
  const rows = sessions?.rows ?? [];
  const total = sessions?.total ?? 0;
  return {
    rows: rows.map((r) => sessionRow(r, t)),
    rowTotal: total,
    rowsCappedNote: t(cappedKey, { shown: rows.length, total }),
  };
}

/**
 * The Commits modal's chart and list from a `CommitsDetail`: commits per
 * day, stacked by repository or workspace, and the sessions that made them
 * (one row per session and day, newest first).
 */
export function commitsDetailData(d: CommitsDetail, split: string, t: TFunction<"dashboard">): MetricDetailData {
  const size = (n: number) => n;
  const stack =
    splitBy(d.daily, size, split, d.repositories, d.workspaces, t) ??
    totalStack(d.daily, size, COMMITS_KEY, t("metric_commits"));
  const today = d.daily[d.daily.length - 1]?.value ?? 0;
  return {
    value: formatCount(d.total),
    context: [t("detail_context_today", { value: formatCount(today) })],
    ...stack,
    ...listData(d.sessions, t, "detail_commits_rows_capped"),
  };
}

const lines = (c: ChurnCounts) => c.additions + c.deletions;

/**
 * The Churn modal's chart and list from a `ChurnDetail`. Unsplit, each day
 * stacks lines added over lines removed; split, each repository's or
 * workspace's segment is its added plus removed lines. The list is the
 * sessions that changed the most lines, one row per session and day.
 */
export function churnDetailData(d: ChurnDetail, split: string, t: TFunction<"dashboard">): MetricDetailData {
  const stack = splitBy(d.daily, lines, split, d.repositories, d.workspaces, t) ?? {
    series: [
      { key: ADDED_KEY, label: t("detail_col_added") },
      { key: REMOVED_KEY, label: t("detail_col_removed") },
    ],
    days: d.daily.map((p) => ({
      date: p.date,
      values: { [ADDED_KEY]: p.value.additions, [REMOVED_KEY]: p.value.deletions },
    })),
  };
  return {
    value: formatChurn(d.total.additions, "added"),
    context: [t("tile_churn_context", { deletions: formatChurn(d.total.deletions, "removed") })],
    ...stack,
    ...listData(d.sessions, t, "detail_churn_rows_capped"),
  };
}
