import type { TFunction } from "i18next";
import type {
  ChurnCounts,
  CommitRow,
  DailyPoint,
  MetricDetail,
  MetricKind,
  MetricSplit,
  RepoSplit,
  RowList,
  SessionRow,
  UsageSessionRow,
} from "../../../types/metrics";
import type { StackDay, StackSeries } from "../primitives/stackedDaily";
import { formatTokens } from "../../chat/formatTokens";
import { formatChurn, formatCount } from "../../../utils/format";
import type { DetailColumn, DetailRow, MetricDetailData, SplitOption } from "./types";
import type dashboardEn from "../../../locales/en/dashboard.json";

type DashboardKey = keyof typeof dashboardEn;

/**
 * Turns `get_metric_detail` answers into what the detail frame draws, for
 * the Sessions, Commits, Churn and Tokens tiles. Pure: no IPC, no React.
 * Every string comes from `dashboard.json` under the metric's own
 * `detail_<metric>_` prefix.
 */

type T = TFunction<"dashboard">;
export type SourceMetric = Extract<MetricKind, "sessions" | "commits" | "churn" | "tokens">;

/** One "split by" choice: the UI value, its label and the wire value. */
interface SourceSplit {
  value: string;
  labelKey: DashboardKey;
  wire: MetricSplit;
}

/** One repository's share, for the list beside the chart. */
export interface RepoShare {
  key: string;
  name: string;
  value: string;
  /** In [0, 1]. */
  share: number;
}

/** What the modal shows outside the frame: the list cap and per-repo share. */
export interface DetailExtras {
  shown: number;
  total: number;
  repositories: readonly RepoShare[];
}

export interface BuiltDetail {
  data: MetricDetailData;
  extras: DetailExtras;
}

export interface BuildContext {
  t: T;
  /** BCP 47 language for dates. */
  lang: string;
  /** The UI split value (one of the source's `splits`). */
  split: string;
}

export interface MetricDetailSource {
  metric: SourceMetric;
  splits: readonly SourceSplit[];
  columns: readonly (Omit<DetailColumn, "label"> & { labelKey: DashboardKey })[];
  formatValue: (n: number) => string;
  /** Shown in place of the frame when the backend answers "not available
   *  yet". Without it, that answer is an ordinary load error. */
  unavailableKey?: DashboardKey;
  build: (detail: MetricDetail, ctx: BuildContext) => BuiltDetail;
}

/** The wire split for a UI split value; unknown values mean no split. */
export function wireSplit(source: MetricDetailSource, split: string): MetricSplit {
  return source.splits.find((s) => s.value === split)?.wire ?? "none";
}

export function sourceSplitOptions(source: MetricDetailSource, t: T): SplitOption[] {
  return source.splits.map((s) => ({
    value: s.value,
    label: t(s.labelKey),
  }));
}

export function sourceColumns(source: MetricDetailSource, t: T): DetailColumn[] {
  return source.columns.map(({ labelKey, ...c }) => ({ ...c, label: t(labelKey) }));
}

/** `true` for the backend's "metric detail not available yet" rejection. */
export function isNotAvailable(error: unknown): boolean {
  const text = error instanceof Error ? error.message : String(error);
  return /not available/i.test(text);
}

/** The local calendar day (`YYYY-MM-DD`) of an RFC3339 timestamp, so a
 *  chart day click matches rows the way the backend bucketed them. */
export function localDay(iso: string): string | undefined {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return undefined;
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function formatWhen(iso: string, lang: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return new Intl.DateTimeFormat(lang, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  }).format(d);
}

function narrow<K extends MetricKind>(detail: MetricDetail, metric: K): Extract<MetricDetail, { metric: K }> {
  if (detail.metric !== metric) {
    throw new Error(`expected ${metric} detail, got ${detail.metric}`);
  }
  return detail as Extract<MetricDetail, { metric: K }>;
}

/** A row's place to open, or empty ids when it has none (the modal then
 *  ignores the click). */
function target(workspaceId: string | null, chatSessionId: string | null, deleted: boolean) {
  const openable = !deleted && !!workspaceId && !!chatSessionId;
  return {
    workspaceId: openable ? (workspaceId as string) : "",
    sessionId: openable ? (chatSessionId as string) : "",
    openable,
  };
}

/** The workspace cell, carrying the "deleted" or "can't open" hint so no
 *  hint-only column of dashes is ever drawn. */
function workspaceCell(
  metric: SourceMetric,
  t: T,
  row: { workspaceName: string | null; workspaceDeleted: boolean },
  openable: boolean,
): string {
  const name = row.workspaceName ?? t(`detail_${metric}_workspace_unknown`);
  if (row.workspaceDeleted) return t(`detail_${metric}_deleted`, { name });
  if (!openable) return t(`detail_${metric}_unopenable`, { name });
  return name;
}

function repoName(metric: SourceMetric, t: T, name: string | null | undefined): string {
  return name ?? t(`detail_${metric}_repo_removed`);
}

/** Series keyed by repository id, labelled from `repositories`; split keys
 *  the list doesn't name still get a series. */
function repoSeries<V>(
  metric: SourceMetric,
  t: T,
  repositories: readonly RepoSplit<V>[],
  daily: readonly DailyPoint<V>[],
): StackSeries[] {
  const series: StackSeries[] = repositories.map((r) => ({
    key: r.repositoryId,
    label: repoName(metric, t, r.name),
  }));
  const known = new Set(series.map((s) => s.key));
  for (const day of daily) {
    for (const key of Object.keys(day.splits)) {
      if (known.has(key)) continue;
      known.add(key);
      series.push({ key, label: repoName(metric, t, null) });
    }
  }
  return series;
}

function shares<V>(
  metric: SourceMetric,
  t: T,
  repositories: readonly RepoSplit<V>[],
  format: (v: V) => string,
): RepoShare[] {
  return repositories.map((r) => ({
    key: r.repositoryId,
    name: repoName(metric, t, r.name),
    value: format(r.value),
    share: Math.max(0, Math.min(1, r.share)),
  }));
}

function listExtras<R>(list: RowList<R>, repositories: RepoShare[]): DetailExtras {
  return { shown: list.rows.length, total: Math.max(list.total, list.rows.length), repositories };
}

const num = (v: string | number) => (typeof v === "number" ? formatCount(v) : v);
const added = (v: string | number) => (typeof v === "number" ? formatChurn(v, "added") : v);
const removed = (v: string | number) => (typeof v === "number" ? formatChurn(v, "removed") : v);
const tokens = (v: string | number) => (typeof v === "number" ? formatTokens(v) : v);

/** Single-series or per-repository days for a count metric. */
function countDays(
  metric: "sessions" | "commits",
  t: T,
  split: MetricSplit,
  daily: readonly DailyPoint<number>[],
  repositories: readonly RepoSplit<number>[],
): { series: StackSeries[]; days: StackDay[] } {
  if (split === "repository") {
    return {
      series: repoSeries(metric, t, repositories, daily),
      days: daily.map((d) => ({ date: d.date, values: d.splits })),
    };
  }
  return {
    series: [{ key: "total", label: t(`detail_${metric}_series_total`) }],
    days: daily.map((d) => ({ date: d.date, values: { total: d.value } })),
  };
}

// ---- sessions --------------------------------------------------------------

function sessionStatus(t: T, row: SessionRow): string {
  if (!row.endedAt) return t("detail_sessions_status_running");
  return row.completedOk ? t("detail_sessions_status_ok") : t("detail_sessions_status_failed");
}

export const SESSIONS_SOURCE: MetricDetailSource = {
  metric: "sessions",
  splits: [
    { value: "none", labelKey: "detail_sessions_split_none", wire: "none" },
    { value: "repository", labelKey: "detail_sessions_split_repository", wire: "repository" },
  ],
  columns: [
    { key: "workspace", labelKey: "detail_sessions_col_workspace" },
    { key: "repository", labelKey: "detail_sessions_col_repository" },
    { key: "status", labelKey: "detail_sessions_col_status" },
    { key: "turns", labelKey: "detail_sessions_col_turns", numeric: true, format: num },
    { key: "started", labelKey: "detail_sessions_col_started" },
  ],
  formatValue: formatCount,
  build(detail, { t, lang, split }) {
    const d = narrow(detail, "sessions");
    const wire = wireSplit(SESSIONS_SOURCE, split);
    const rows: DetailRow[] = d.sessions.rows.map((s) => {
      const to = target(s.workspaceId, s.chatSessionId, s.workspaceDeleted);
      return {
        id: s.agentSessionId,
        workspaceId: to.workspaceId,
        sessionId: to.sessionId,
        date: localDay(s.startedAt),
        cells: {
          workspace: workspaceCell("sessions", t, s, to.openable),
          repository: repoName("sessions", t, s.repositoryName),
          status: sessionStatus(t, s),
          turns: s.turnCount,
          started: formatWhen(s.startedAt, lang),
        },
      };
    });
    const repos = shares("sessions", t, d.repositories, formatCount);
    return {
      data: {
        value: formatCount(d.total),
        ...countDays("sessions", t, wire, d.daily, d.repositories),
        rows,
      },
      extras: listExtras(d.sessions, repos),
    };
  },
};

// ---- commits and churn -----------------------------------------------------

function commitRows(metric: "commits" | "churn", t: T, lang: string, list: RowList<CommitRow>): DetailRow[] {
  return list.rows.map((c) => {
    const to = target(c.workspaceId, c.chatSessionId, c.workspaceDeleted);
    return {
      id: `${c.workspaceId}:${c.sha}`,
      workspaceId: to.workspaceId,
      sessionId: to.sessionId,
      date: localDay(c.committedAt),
      cells: {
        commit: c.sha.slice(0, 8),
        workspace: workspaceCell(metric, t, c, to.openable),
        repository: repoName(metric, t, c.repositoryName),
        time: formatWhen(c.committedAt, lang),
        added: c.additions,
        removed: c.deletions,
      },
    };
  });
}

export const COMMITS_SOURCE: MetricDetailSource = {
  metric: "commits",
  splits: [
    { value: "none", labelKey: "detail_commits_split_none", wire: "none" },
    { value: "repository", labelKey: "detail_commits_split_repository", wire: "repository" },
  ],
  columns: [
    { key: "commit", labelKey: "detail_commits_col_commit" },
    { key: "workspace", labelKey: "detail_commits_col_workspace" },
    { key: "repository", labelKey: "detail_commits_col_repository" },
    { key: "time", labelKey: "detail_commits_col_time" },
    { key: "added", labelKey: "detail_commits_col_added", numeric: true, format: added },
    { key: "removed", labelKey: "detail_commits_col_removed", numeric: true, format: removed },
  ],
  formatValue: formatCount,
  build(detail, { t, lang, split }) {
    const d = narrow(detail, "commits");
    const wire = wireSplit(COMMITS_SOURCE, split);
    return {
      data: {
        value: formatCount(d.total),
        ...countDays("commits", t, wire, d.daily, d.repositories),
        rows: commitRows("commits", t, lang, d.commits),
      },
      extras: listExtras(d.commits, shares("commits", t, d.repositories, formatCount)),
    };
  },
};

const lines = (c: ChurnCounts) => c.additions + c.deletions;

export const CHURN_SOURCE: MetricDetailSource = {
  metric: "churn",
  splits: [
    { value: "none", labelKey: "detail_churn_split_none", wire: "none" },
    { value: "repository", labelKey: "detail_churn_split_repository", wire: "repository" },
  ],
  columns: [
    { key: "commit", labelKey: "detail_churn_col_commit" },
    { key: "workspace", labelKey: "detail_churn_col_workspace" },
    { key: "repository", labelKey: "detail_churn_col_repository" },
    { key: "added", labelKey: "detail_churn_col_added", numeric: true, format: added },
    { key: "removed", labelKey: "detail_churn_col_removed", numeric: true, format: removed },
    { key: "time", labelKey: "detail_churn_col_time" },
  ],
  formatValue: formatCount,
  build(detail, { t, lang, split }) {
    const d = narrow(detail, "churn");
    const byRepo = wireSplit(CHURN_SOURCE, split) === "repository";
    // Unsplit: additions and deletions stacked per day. By repository:
    // each repository's lines changed (additions plus deletions).
    const series: StackSeries[] = byRepo
      ? repoSeries("churn", t, d.repositories, d.daily)
      : [
          { key: "added", label: t("detail_churn_series_added") },
          { key: "removed", label: t("detail_churn_series_removed") },
        ];
    const days: StackDay[] = d.daily.map((day) => ({
      date: day.date,
      values: byRepo
        ? Object.fromEntries(Object.entries(day.splits).map(([k, v]) => [k, lines(v)]))
        : { added: day.value.additions, removed: day.value.deletions },
    }));
    const churnText = (c: ChurnCounts) =>
      `${formatChurn(c.additions, "added")} ${formatChurn(c.deletions, "removed")}`;
    return {
      data: {
        value: formatChurn(d.total.additions, "added"),
        context: [t("detail_churn_context", { removed: formatChurn(d.total.deletions, "removed") })],
        series,
        days,
        rows: commitRows("churn", t, lang, d.commits),
      },
      extras: listExtras(d.commits, shares("churn", t, d.repositories, churnText)),
    };
  },
};

// ---- tokens ----------------------------------------------------------------

/** The bucket for a day's tokens no split key accounts for (turns before
 *  per-turn usage, or deleted workspaces). */
export const UNRECORDED_KEY = "__unrecorded__";

function usageRows(t: T, list: RowList<UsageSessionRow>): DetailRow[] {
  return list.rows.map((s) => {
    const to = target(s.workspaceId, s.chatSessionId, s.workspaceDeleted);
    return {
      id: s.agentSessionId,
      workspaceId: to.workspaceId,
      sessionId: to.sessionId,
      cells: {
        workspace: workspaceCell("tokens", t, s, to.openable),
        repository: repoName("tokens", t, s.repositoryName),
        models: s.models.join(", "),
        turns: s.turnCount,
        tokens: s.totalTokens,
      },
    };
  });
}

const pct = (share: number) => Math.round(Math.max(0, Math.min(1, share)) * 100);

export const TOKENS_SOURCE: MetricDetailSource = {
  metric: "tokens",
  splits: [
    { value: "model", labelKey: "detail_tokens_split_model", wire: "model" },
    { value: "backend", labelKey: "detail_tokens_split_backend", wire: "backend_kind" },
    { value: "repository", labelKey: "detail_tokens_split_repository", wire: "repository" },
    { value: "effort", labelKey: "detail_tokens_split_effort", wire: "effort" },
  ],
  columns: [
    { key: "workspace", labelKey: "detail_tokens_col_workspace" },
    { key: "repository", labelKey: "detail_tokens_col_repository" },
    { key: "models", labelKey: "detail_tokens_col_models" },
    { key: "turns", labelKey: "detail_tokens_col_turns", numeric: true, format: num },
    { key: "tokens", labelKey: "detail_tokens_col_tokens", numeric: true, format: tokens },
  ],
  formatValue: formatTokens,
  unavailableKey: "detail_tokens_unavailable",
  build(detail, { t, split }) {
    const d = narrow(detail, "tokens");
    const wire = wireSplit(TOKENS_SOURCE, split);
    const series: StackSeries[] =
      wire === "repository"
        ? repoSeries("tokens", t, d.repositories, d.daily)
        : [...new Set(d.daily.flatMap((day) => Object.keys(day.splits)))]
            .sort()
            .map((key) => ({ key, label: key }));
    const days: StackDay[] = d.daily.map((day) => {
      const accounted = Object.values(day.splits).reduce((a, b) => a + b, 0);
      const rest = Math.max(0, day.value - accounted);
      return { date: day.date, values: rest > 0 ? { ...day.splits, [UNRECORDED_KEY]: rest } : day.splits };
    });
    if (days.some((day) => (day.values[UNRECORDED_KEY] ?? 0) > 0)) {
      series.push({
        key: UNRECORDED_KEY,
        label: t(wire === "model" ? "detail_tokens_no_model" : "detail_tokens_not_recorded"),
      });
    }
    const context = [
      t("detail_tokens_context", {
        input: formatTokens(d.inputTokens),
        output: formatTokens(d.outputTokens),
        cached: formatTokens(d.cacheReadTokens),
      }),
      t("detail_tokens_reported", { reported: pct(d.reportedShare), estimated: pct(d.estimatedShare) }),
    ];
    return {
      data: {
        value: formatTokens(d.totalTokens),
        context,
        series,
        days,
        marker: d.firstTurnUsageDate
          ? { date: d.firstTurnUsageDate, label: t("detail_tokens_marker") }
          : undefined,
        rows: usageRows(t, d.topSessions),
      },
      extras: listExtras(d.topSessions, shares("tokens", t, d.repositories, formatTokens)),
    };
  },
};

/** The tiles this module wires; the others keep the modal's own loader. */
export const METRIC_DETAIL_SOURCES: Partial<Record<MetricKind, MetricDetailSource>> = {
  sessions: SESSIONS_SOURCE,
  commits: COMMITS_SOURCE,
  churn: CHURN_SOURCE,
  tokens: TOKENS_SOURCE,
};
