import type { TFunction } from "i18next";
import { describe, expect, it } from "vitest";
import type {
  ChurnDetail,
  CommitSessionRow,
  CommitsDetail,
  DailyPoint,
  SessionRow,
  SessionsDetail,
} from "../../../types/metrics";
import { churnDetailData, commitsDetailData } from "./commitsDetail";
import { metricDetailLoader } from "./metricLoaders";
import { backendName, sessionsDetailData } from "./sessionsDetail";
import { MAX_NAMED_SERIES, OTHER_KEY, UNPLACED_KEY, splitStack } from "./splitSeries";
import { wireSplit } from "./sessionRows";
import type { StackDay } from "../primitives/stackedDaily";

const t = ((key: string) => key) as unknown as TFunction<"dashboard">;
const instant = (iso: string) => iso;

const point = <T>(date: string, value: T, splits: Record<string, T> = {}): DailyPoint<T> => ({ date, value, splits });

const sum = (day: StackDay) => Object.values(day.values).reduce((a, b) => a + b, 0);

function sessionRow(over: Partial<SessionRow> = {}): SessionRow {
  return {
    agentSessionId: "agent-1",
    chatSessionId: "chat-1",
    workspaceId: "ws-1",
    workspaceName: "seed-shop",
    workspaceDeleted: false,
    repositoryId: "repo-1",
    repositoryName: "claudette",
    startedAt: "2026-12-20T10:00:00Z",
    endedAt: null,
    turnCount: 7,
    completedOk: false,
    ...over,
  };
}

function commitSession(over: Partial<CommitSessionRow> = {}): CommitSessionRow {
  return {
    agentSessionId: "agent-1",
    chatSessionId: "chat-1",
    workspaceId: "ws-1",
    workspaceName: "seed-shop",
    workspaceDeleted: false,
    repositoryId: "repo-1",
    repositoryName: "claudette",
    day: "2026-12-20",
    commits: 3,
    additions: 40,
    deletions: 5,
    lastCommittedAt: "2026-12-20T11:00:00Z",
    ...over,
  };
}

describe("splitStack", () => {
  const labels = { label: (k: string) => `name:${k}`, unplaced: "unplaced", other: "other" };

  it("puts the blank key and any uncovered value in one unplaced series", () => {
    const { series, days } = splitStack([point("d1", 5, { a: 2, "": 1 })], (n: number) => n, labels);
    expect(series.map((s) => s.key)).toEqual(["a", UNPLACED_KEY]);
    expect(days[0].values).toEqual({ a: 2, [UNPLACED_KEY]: 3 });
  });

  it("pools keys past the largest few into Other, and every day still adds up", () => {
    const splits = Object.fromEntries(Array.from({ length: 8 }, (_, i) => [`k${i}`, 8 - i]));
    const value = Object.values(splits).reduce((a, b) => a + b, 0);
    const { series, days } = splitStack([point("d1", value, splits)], (n: number) => n, labels);
    expect(series).toHaveLength(MAX_NAMED_SERIES + 1);
    expect(series.slice(0, MAX_NAMED_SERIES).map((s) => s.key)).toEqual(["k0", "k1", "k2", "k3"]);
    expect(series[MAX_NAMED_SERIES]).toEqual({ key: OTHER_KEY, label: "other" });
    expect(sum(days[0])).toBe(value);
  });

  it("keeps one more key rather than an Other of one", () => {
    const splits = { a: 5, b: 4, c: 3, d: 2, e: 1 };
    const { series } = splitStack([point("d1", 15, splits)], (n: number) => n, labels);
    expect(series.map((s) => s.key)).toEqual(["a", "b", "c", "d", "e"]);
  });
});

describe("sessionsDetailData", () => {
  const detail: SessionsDetail = {
    total: 4,
    daily: [point("2026-12-20", 4, { opus: 2, codex_native: 1, "": 1 })],
    repositories: [{ repositoryId: "repo-1", name: "claudette", value: 4, share: 1 }],
    sessions: { rows: [sessionRow(), sessionRow({ agentSessionId: "agent-2", chatSessionId: null })], total: 9 },
  };

  it("stacks by model with an unattributed series, and lists sessions by start day", () => {
    const d = sessionsDetailData(detail, "model", t, instant);
    expect(d.value).toBe("4");
    expect(d.series.map((s) => s.label)).toEqual(["opus", "codex_native", "detail_series_unattributed"]);
    expect(sum(d.days[0])).toBe(4);
    expect(d.rows[0]).toMatchObject({
      sessionId: "chat-1",
      workspaceId: "ws-1",
      date: "2026-12-20",
      openable: true,
      cells: { session: "seed-shop", repository: "claudette", turns: 7 },
    });
    expect(d.rows[1]).toMatchObject({ openable: false, hint: "detail_hint_unlinked" });
    expect(d.rowTotal).toBe(9);
  });

  it("names backends by product", () => {
    const d = sessionsDetailData(detail, "backend", t, instant);
    expect(d.series.map((s) => s.label)).toContain("Codex");
    expect(backendName("someday_new")).toBe("someday_new");
  });

  it("splits by repository with repository names", () => {
    const byRepo = { ...detail, daily: [point("2026-12-20", 4, { "repo-1": 4 })] };
    expect(sessionsDetailData(byRepo, "repository", t, instant).series).toEqual([
      { key: "repo-1", label: "claudette" },
    ]);
  });
});

describe("commitsDetailData and churnDetailData", () => {
  const commits: CommitsDetail = {
    total: 5,
    daily: [point("2026-12-19", 0), point("2026-12-20", 5, { "ws-1": 3, "ws-gone": 2 })],
    repositories: [],
    commits: { rows: [], total: 5 },
    sessions: { rows: [commitSession(), commitSession({ workspaceId: "ws-gone", workspaceDeleted: true, chatSessionId: null, workspaceName: null })], total: 2 },
    workspaces: [
      { workspaceId: "ws-1", name: "seed-shop", deleted: false },
      { workspaceId: "ws-gone", name: null, deleted: true },
    ],
  };

  it("stacks commits by workspace and lists one row per session and day", () => {
    const d = commitsDetailData(commits, "workspace", t);
    expect(d.value).toBe("5");
    expect(d.series).toEqual([
      { key: "ws-1", label: "seed-shop" },
      { key: "ws-gone", label: "detail_workspace_deleted" },
    ]);
    expect(d.rows[0]).toMatchObject({ date: "2026-12-20", cells: { commits: 3, added: 40, removed: 5 } });
    expect(d.rows[1]).toMatchObject({ openable: false, hint: "detail_hint_deleted", cells: { session: "detail_workspace_deleted" } });
    expect(new Set(d.rows.map((r) => r.id)).size).toBe(2);
  });

  it("tolerates a host that sends no session list", () => {
    const { sessions: _sessions, workspaces: _workspaces, ...old } = commits;
    const d = commitsDetailData(old, "none", t);
    expect(d.rows).toEqual([]);
    expect(d.series).toHaveLength(1);
  });

  it("stacks churn as added over removed when unsplit", () => {
    const churn: ChurnDetail = {
      total: { additions: 40, deletions: 5 },
      daily: [point("2026-12-20", { additions: 40, deletions: 5 })],
      repositories: [],
      commits: { rows: [], total: 0 },
      sessions: { rows: [commitSession()], total: 1 },
    };
    const d = churnDetailData(churn, "repository", t);
    expect(sum(d.days[0])).toBe(45);
    const plain = churnDetailData(churn, "none", t);
    expect(plain.days[0].values).toEqual({ added: 40, removed: 5 });
  });
});

describe("loaders", () => {
  it("every tile but tokens has a loader", () => {
    for (const m of ["sessions", "success", "commits", "churn", "cost"] as const) {
      expect(metricDetailLoader(m, t, "en")).toBeTypeOf("function");
    }
    expect(metricDetailLoader("tokens", t, "en")).toBeUndefined();
  });

  it("sends the workspace split on the wire", () => {
    expect(wireSplit("workspace")).toBe("workspace");
  });
});
