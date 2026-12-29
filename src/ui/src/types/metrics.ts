export interface DashboardMetrics {
  activeSessions: number;
  sessionsToday: number;
  commitsToday: number;
  additions7d: number;
  deletions7d: number;
  cost30dUsd: number;
  successRate30d: number;
  /** 14 entries, oldest first. */
  commitsDaily14d: number[];
  /** 30 entries, oldest first. */
  costDaily30d: number[];
  totalInputTokens30d: number;
  totalOutputTokens30d: number;
  /** Cache hit rate [0, 1] over 30 days (live data only). */
  cacheHitRate30d: number;
  /** 30 entries, oldest first. Input + output tokens per day. */
  tokensDaily30d: number[];
}

export interface WorkspaceMetrics {
  commitsCount: number;
  additions: number;
  deletions: number;
  latestSessionTurns: number;
  totalInputTokens: number;
  totalOutputTokens: number;
}

export interface RepoLeaderRow {
  repositoryId: string;
  sessions: number;
  commits: number;
  totalCostUsd: number;
  totalInputTokens: number;
  totalOutputTokens: number;
}

export interface HeatmapCell {
  dow: number;
  week: number;
  count: number;
}

export interface SessionDot {
  endedAt: string;
  completedOk: boolean;
  workspaceId: string;
}

export interface AnalyticsMetrics {
  repoLeaderboard: RepoLeaderRow[];
  /** 91 entries (7 × 13). */
  heatmap: HeatmapCell[];
  /** 8 buckets. */
  turnHistogram: number[];
  topSlashCommands: [string, number][];
  recentSessions24h: SessionDot[];
}

/**
 * Time window for the dashboard and analytics metrics. Optional on every
 * call: omitting it keeps each command's existing fixed windows.
 */
export type MetricsRange = "today" | "7d" | "30d";

/**
 * Per-workspace usage totals for a range. camelCase on the wire, like the
 * other metrics types (`#[serde(rename_all = "camelCase")]` on the Rust
 * struct).
 */
export interface WorkspaceUsageTotals {
  workspaceId: string;
  chatCount: number;
  totalTokens: number;
  costUsd: number;
}

// ---- get_metric_detail ------------------------------------------------------
// Mirrors `src/model/metric_detail.rs`. camelCase on the wire; the top-level
// `MetricDetail` is tagged by `metric`.

export type MetricKind = "sessions" | "success" | "commits" | "churn" | "cost" | "tokens";

/**
 * How the daily series is split. Every metric accepts `none` and
 * `repository`. Sessions also accepts `model` and `backend_kind`; commits and
 * churn also accept `workspace`; cost and tokens also accept `model`,
 * `backend_kind` and `effort`.
 */
export type MetricSplit = "none" | "repository" | "model" | "backend_kind" | "effort" | "workspace";

/**
 * One local calendar day (`YYYY-MM-DD`). `splits` is keyed by split key (for
 * `repository`, the repository id) and empty when the series is not split.
 */
export interface DailyPoint<T> {
  date: string;
  value: T;
  splits: Record<string, T>;
}

/** `name` is null when the repository has been removed. `share` is in [0, 1]. */
export interface RepoSplit<T> {
  repositoryId: string;
  name: string | null;
  value: T;
  share: number;
}

/** At most 200 `rows`; `total` is how many matched ("N of M"). */
export interface RowList<T> {
  rows: T[];
  total: number;
}

/**
 * Timestamps are RFC3339 UTC. `workspaceDeleted` rows belong to a deleted
 * workspace and cannot be opened.
 */
export interface SessionRow {
  /** The agent backend's session id (`agent_sessions.id`); not a chat id. */
  agentSessionId: string;
  /**
   * The conversation to open (`chat_sessions.id`), or null when it cannot be
   * resolved: the workspace or chat was deleted, or the chat has since moved
   * to a new agent session (cleared, rolled back or switched harness).
   * Never pass `agentSessionId` where a chat id is expected.
   */
  chatSessionId: string | null;
  workspaceId: string | null;
  workspaceName: string | null;
  workspaceDeleted: boolean;
  repositoryId: string;
  repositoryName: string | null;
  startedAt: string;
  endedAt: string | null;
  turnCount: number;
  completedOk: boolean;
}

export interface SessionsDetail {
  total: number;
  daily: DailyPoint<number>[];
  repositories: RepoSplit<number>[];
  sessions: RowList<SessionRow>;
}

/** `rate` is 0 when `ended` is 0. */
export interface SuccessCounts {
  completedOk: number;
  ended: number;
  rate: number;
}

export interface FailedSessionRow extends SessionRow {
  /** Always null until sessions record an end reason. */
  endReason: string | null;
}

export interface EndReasonCount {
  reason: string;
  count: number;
}

export interface SuccessDetail {
  average: SuccessCounts;
  /** Live sessions in the range that have not ended; excluded from rates. */
  runningCount: number;
  daily: DailyPoint<SuccessCounts>[];
  repositories: RepoSplit<SuccessCounts>[];
  /** Always empty until sessions record an end reason. */
  reasons: EndReasonCount[];
  failedSessions: RowList<FailedSessionRow>;
}

export interface CommitRow {
  sha: string;
  /** The agent backend session that made the commit, when recorded. */
  agentSessionId: string | null;
  /**
   * The conversation to open (`chat_sessions.id`), or null when it cannot be
   * resolved: the workspace or chat was deleted, or the chat has since moved
   * to a new agent session (cleared, rolled back or switched harness).
   * Never pass `agentSessionId` where a chat id is expected.
   */
  chatSessionId: string | null;
  workspaceId: string;
  workspaceName: string | null;
  workspaceDeleted: boolean;
  repositoryId: string;
  repositoryName: string | null;
  committedAt: string;
  additions: number;
  deletions: number;
  filesChanged: number;
}

/** One agent session's commits in one workspace on one local day. */
export interface CommitSessionRow {
  /** The agent backend session that made the commits, when recorded. */
  agentSessionId: string | null;
  /** The conversation to open, resolved like `CommitRow.chatSessionId`. */
  chatSessionId: string | null;
  workspaceId: string;
  workspaceName: string | null;
  workspaceDeleted: boolean;
  repositoryId: string;
  repositoryName: string | null;
  /** Local `YYYY-MM-DD`, bucketed like `daily`. */
  day: string;
  commits: number;
  additions: number;
  deletions: number;
  lastCommittedAt: string;
}

/** A workspace split key's name; `name` is null when none was kept. */
export interface WorkspaceLabel {
  workspaceId: string;
  name: string | null;
  deleted: boolean;
}

export interface CommitsDetail {
  total: number;
  daily: DailyPoint<number>[];
  repositories: RepoSplit<number>[];
  commits: RowList<CommitRow>;
  /** Commits grouped by session and day, newest first. Absent from a
   *  host older than this field. */
  sessions?: RowList<CommitSessionRow>;
  /** Names for the split keys when split by workspace. */
  workspaces?: WorkspaceLabel[];
}

export interface ChurnCounts {
  additions: number;
  deletions: number;
}

export interface ChurnDetail {
  total: ChurnCounts;
  daily: DailyPoint<ChurnCounts>[];
  repositories: RepoSplit<ChurnCounts>[];
  /** Largest first, by additions plus deletions. */
  commits: RowList<CommitRow>;
  /** Commits grouped by session and day, largest first. */
  sessions?: RowList<CommitSessionRow>;
  /** Names for the split keys when split by workspace. */
  workspaces?: WorkspaceLabel[];
}

export type CostSource = "reported" | "estimated" | "mixed" | "none";

export interface UsageSessionRow {
  /** The agent backend's session id (`agent_sessions.id`); not a chat id. */
  agentSessionId: string;
  /**
   * The conversation to open (`chat_sessions.id`), or null when it cannot be
   * resolved: the workspace or chat was deleted, or the chat has since moved
   * to a new agent session (cleared, rolled back or switched harness).
   * Never pass `agentSessionId` where a chat id is expected.
   */
  chatSessionId: string | null;
  workspaceId: string | null;
  workspaceName: string | null;
  workspaceDeleted: boolean;
  repositoryId: string;
  repositoryName: string | null;
  models: string[];
  turnCount: number;
  costSource: CostSource;
  costUsd: number;
  totalTokens: number;
  /**
   * Local `YYYY-MM-DD` of the session, bucketed like `daily`, so a chart day
   * can filter the list. Optional: not serialised by Rust yet (task 3b adds
   * it with `turn_usage`); rows without it never match a day filter.
   */
  day?: string | null;
}

/** Not served yet: requesting `cost` returns a "not available" error. */
export interface CostDetail {
  totalUsd: number;
  reportedShare: number;
  estimatedShare: number;
  noModelUsd: number;
  firstTurnUsageDate: string | null;
  daily: DailyPoint<number>[];
  repositories: RepoSplit<number>[];
  topSessions: RowList<UsageSessionRow>;
}

/** Not served yet: requesting `tokens` returns a "not available" error. */
export interface TokensDetail {
  totalTokens: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  reportedShare: number;
  estimatedShare: number;
  noModelTokens: number;
  firstTurnUsageDate: string | null;
  daily: DailyPoint<number>[];
  repositories: RepoSplit<number>[];
  topSessions: RowList<UsageSessionRow>;
}

export type MetricDetail =
  | ({ metric: "sessions" } & SessionsDetail)
  | ({ metric: "success" } & SuccessDetail)
  | ({ metric: "commits" } & CommitsDetail)
  | ({ metric: "churn" } & ChurnDetail)
  | ({ metric: "cost" } & CostDetail)
  | ({ metric: "tokens" } & TokensDetail);

export type UsageRange = "24h" | "7d" | "30d";

/** One (harness, backend kind, model) group of per-turn usage rows. */
export interface UsageBreakdownRow {
  harness: string | null;
  backendKind: string | null;
  /** "unknown" when the turns recorded no model. */
  model: string;
  turns: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
  subagentTokens: number;
  /** Summed cost; null when no turn in the group has a known cost. */
  cost: number | null;
  /** The part of `cost` that was estimated from public prices. */
  estimatedCost: number;
  /** Turns whose cost was estimated, even when the estimate is $0. */
  estimatedTurns: number;
  /** Turns in the group with no known cost. */
  unpricedTurns: number;
}

export interface UsageBreakdown {
  range: UsageRange;
  rows: UsageBreakdownRow[];
}

/** Per-chat-session spend and token summary from `turn_usage` (+ legacy fallback). */
export interface SessionCostSummary {
  /** Summed USD cost (reported + estimated), or null when no priced turns exist. */
  costUsd: number | null;
  /** True when at least one priced turn used a list-price estimate. */
  hasEstimated: boolean;
  /** Count of recorded turns in this session with no known price. */
  unpricedTurns: number;
  inputTokens: number;
  outputTokens: number;
  cacheReadTokens: number;
  cacheCreationTokens: number;
}
