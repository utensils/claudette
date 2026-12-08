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
