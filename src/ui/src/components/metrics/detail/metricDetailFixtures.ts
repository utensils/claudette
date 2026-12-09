import type {
  ChurnDetail,
  CommitRow,
  CommitsDetail,
  MetricDetail,
  SessionRow,
  SessionsDetail,
  TokensDetail,
  UsageSessionRow,
} from "../../../types/metrics";

/** Fixtures for the Sessions, Commits, Churn and Tokens detail tests,
 *  built from the wire types in `types/metrics.ts`. */

export function makeSessionRow(over: Partial<SessionRow> = {}): SessionRow {
  return {
    agentSessionId: "agent-1",
    chatSessionId: "chat-1",
    workspaceId: "ws-1",
    workspaceName: "checkout",
    workspaceDeleted: false,
    repositoryId: "repo-shop",
    repositoryName: "seed-shop",
    startedAt: "2026-12-01T12:00:00Z",
    endedAt: "2026-12-01T13:00:00Z",
    turnCount: 12,
    completedOk: true,
    ...over,
  };
}

export function makeCommitRow(over: Partial<CommitRow> = {}): CommitRow {
  return {
    sha: "abcdef1234567890",
    agentSessionId: "agent-1",
    chatSessionId: "chat-1",
    workspaceId: "ws-1",
    workspaceName: "checkout",
    workspaceDeleted: false,
    repositoryId: "repo-shop",
    repositoryName: "seed-shop",
    committedAt: "2026-12-01T12:00:00Z",
    additions: 40,
    deletions: 5,
    filesChanged: 3,
    ...over,
  };
}

export function makeUsageRow(over: Partial<UsageSessionRow> = {}): UsageSessionRow {
  return {
    agentSessionId: "agent-1",
    chatSessionId: "chat-1",
    workspaceId: "ws-1",
    workspaceName: "checkout",
    workspaceDeleted: false,
    repositoryId: "repo-shop",
    repositoryName: "seed-shop",
    models: ["opus-5.5"],
    turnCount: 40,
    costSource: "reported",
    costUsd: 12.5,
    totalTokens: 1_200_000,
    ...over,
  };
}

const repos = <V>(shop: V, site: V) => [
  { repositoryId: "repo-shop", name: "seed-shop", value: shop, share: 0.75 },
  { repositoryId: "repo-site", name: null, value: site, share: 0.25 },
];

export function sessionsDetail(over: Partial<SessionsDetail> = {}): MetricDetail {
  return {
    metric: "sessions",
    total: 4,
    daily: [
      { date: "2026-12-01", value: 3, splits: { "repo-shop": 2, "repo-site": 1 } },
      { date: "2026-12-02", value: 1, splits: { "repo-shop": 1 } },
    ],
    repositories: repos(3, 1),
    sessions: {
      rows: [
        makeSessionRow(),
        makeSessionRow({
          agentSessionId: "agent-2",
          chatSessionId: null,
          workspaceName: "docs",
          repositoryId: "repo-site",
          repositoryName: null,
          endedAt: null,
        }),
        makeSessionRow({
          agentSessionId: "agent-3",
          chatSessionId: null,
          workspaceId: null,
          workspaceName: "old-spike",
          workspaceDeleted: true,
          completedOk: false,
        }),
      ],
      total: 3,
    },
    ...over,
  };
}

export function commitsDetail(over: Partial<CommitsDetail> = {}): MetricDetail {
  return {
    metric: "commits",
    total: 2,
    daily: [
      { date: "2026-12-01", value: 1, splits: { "repo-shop": 1 } },
      { date: "2026-12-02", value: 1, splits: { "repo-site": 1 } },
    ],
    repositories: repos(1, 1),
    commits: {
      rows: [
        makeCommitRow(),
        makeCommitRow({
          sha: "0123456789abcdef",
          chatSessionId: null,
          repositoryId: "repo-site",
          repositoryName: null,
          committedAt: "2026-12-02T12:00:00Z",
        }),
      ],
      total: 2,
    },
    ...over,
  };
}

export function churnDetail(over: Partial<ChurnDetail> = {}): MetricDetail {
  return {
    metric: "churn",
    total: { additions: 140, deletions: 25 },
    daily: [
      {
        date: "2026-12-01",
        value: { additions: 100, deletions: 20 },
        splits: { "repo-shop": { additions: 100, deletions: 20 } },
      },
      {
        date: "2026-12-02",
        value: { additions: 40, deletions: 5 },
        splits: { "repo-site": { additions: 40, deletions: 5 } },
      },
    ],
    repositories: repos({ additions: 100, deletions: 20 }, { additions: 40, deletions: 5 }),
    commits: {
      rows: [
        makeCommitRow({ additions: 100, deletions: 20 }),
        makeCommitRow({
          sha: "0123456789abcdef",
          chatSessionId: null,
          workspaceDeleted: true,
          committedAt: "2026-12-02T12:00:00Z",
        }),
      ],
      total: 2,
    },
    ...over,
  };
}

/** Split by model: day 1 has 300 tokens no model accounts for. */
export function tokensDetail(over: Partial<TokensDetail> = {}): MetricDetail {
  return {
    metric: "tokens",
    totalTokens: 2_000,
    inputTokens: 1_500,
    outputTokens: 500,
    cacheReadTokens: 900,
    cacheCreationTokens: 100,
    reportedShare: 0.8,
    estimatedShare: 0.2,
    noModelTokens: 300,
    firstTurnUsageDate: "2026-12-02",
    daily: [
      { date: "2026-12-01", value: 1_000, splits: { "opus-5.5": 700 } },
      { date: "2026-12-02", value: 1_000, splits: { "opus-5.5": 600, "haiku-5.5": 400 } },
    ],
    repositories: repos(1_500, 500),
    topSessions: {
      rows: [
        makeUsageRow(),
        makeUsageRow({ agentSessionId: "agent-2", chatSessionId: null, models: [] }),
      ],
      total: 9,
    },
    ...over,
  };
}
