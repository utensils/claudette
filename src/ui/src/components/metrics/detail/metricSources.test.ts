import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import {
  CHURN_SOURCE,
  COMMITS_SOURCE,
  isNotAvailable,
  localDay,
  SESSIONS_SOURCE,
  TOKENS_SOURCE,
  UNRECORDED_KEY,
  wireSplit,
  type MetricDetailSource,
} from "./metricSources";
import { churnDetail, commitsDetail, sessionsDetail, tokensDetail } from "./metricDetailFixtures";
import type { MetricDetail } from "../../../types/metrics";

const t = i18n.getFixedT("en", "dashboard");
const build = (source: MetricDetailSource, detail: MetricDetail, split: string) =>
  source.build(detail, { t, lang: "en", split });

describe("wire splits", () => {
  it("offers none then repository for sessions, commits and churn", () => {
    for (const source of [SESSIONS_SOURCE, COMMITS_SOURCE, CHURN_SOURCE]) {
      expect(source.splits.map((s) => s.wire)).toEqual(["none", "repository"]);
    }
  });

  it("maps the tokens backend split to backend_kind", () => {
    expect(TOKENS_SOURCE.splits.map((s) => s.value)).toEqual(["model", "backend", "repository", "effort"]);
    expect(wireSplit(TOKENS_SOURCE, "backend")).toBe("backend_kind");
    expect(wireSplit(TOKENS_SOURCE, "effort")).toBe("effort");
  });
});

describe("localDay", () => {
  it("uses the local calendar day, not the UTC date prefix", () => {
    const d = new Date(2026, 11, 1, 23, 30);
    expect(localDay(d.toISOString())).toBe("2026-12-01");
    expect(localDay("garbage")).toBeUndefined();
  });
});

describe("isNotAvailable", () => {
  it("matches the backend's not-available rejection only", () => {
    expect(isNotAvailable("metric detail not available yet for 'tokens'")).toBe(true);
    expect(isNotAvailable(new Error("database is locked"))).toBe(false);
  });
});

describe("sessions", () => {
  it("draws one total series unsplit", () => {
    const { data } = build(SESSIONS_SOURCE, sessionsDetail(), "none");
    expect(data.value).toBe("4");
    expect(data.series).toEqual([{ key: "total", label: "Sessions" }]);
    expect(data.days.map((d) => d.values)).toEqual([{ total: 3 }, { total: 1 }]);
  });

  it("stacks repositories by id, naming removed ones", () => {
    const { data, extras } = build(SESSIONS_SOURCE, sessionsDetail(), "repository");
    expect(data.series).toEqual([
      { key: "repo-shop", label: "seed-shop" },
      { key: "repo-site", label: "Removed repository" },
    ]);
    expect(data.days[0].values).toEqual({ "repo-shop": 2, "repo-site": 1 });
    expect(extras.repositories.map((r) => [r.name, r.value, r.share])).toEqual([
      ["seed-shop", "3", 0.75],
      ["Removed repository", "1", 0.25],
    ]);
  });

  it("opens rows by chat id; rows without one carry empty ids and a hint", () => {
    const { data } = build(SESSIONS_SOURCE, sessionsDetail(), "none");
    const [open, moved, deleted] = data.rows;
    expect([open.workspaceId, open.sessionId]).toEqual(["ws-1", "chat-1"]);
    expect(open.cells.workspace).toBe("checkout");
    expect(open.cells.status).toBe("Finished cleanly");
    expect([moved.workspaceId, moved.sessionId]).toEqual(["", ""]);
    expect(moved.cells.workspace).toBe("docs · chat can't be opened");
    expect(moved.cells.status).toBe("Running");
    expect([deleted.workspaceId, deleted.sessionId]).toEqual(["", ""]);
    expect(deleted.cells.workspace).toBe("old-spike · workspace deleted");
    expect(deleted.cells.status).toBe("Didn't finish cleanly");
    expect(open.date).toBe(localDay("2026-12-01T12:00:00Z"));
  });

  it("reports the list cap from the response total", () => {
    const capped = sessionsDetail({ sessions: { rows: [], total: 0 } });
    expect(build(SESSIONS_SOURCE, capped, "none").extras).toMatchObject({ shown: 0, total: 0 });
    const detail = sessionsDetail();
    if (detail.metric !== "sessions") throw new Error("fixture");
    detail.sessions.total = 312;
    expect(build(SESSIONS_SOURCE, detail, "none").extras).toMatchObject({ shown: 3, total: 312 });
  });

  it("rejects an answer for another metric", () => {
    expect(() => build(SESSIONS_SOURCE, commitsDetail(), "none")).toThrow(/sessions/);
  });
});

describe("commits", () => {
  it("lists sha, repository, time and lines, with unique row ids", () => {
    const { data } = build(COMMITS_SOURCE, commitsDetail(), "none");
    expect(data.value).toBe("2");
    expect(data.series).toEqual([{ key: "total", label: "Commits" }]);
    expect(data.rows[0].cells).toMatchObject({ commit: "abcdef12", repository: "seed-shop", added: 40, removed: 5 });
    expect(data.rows[0].id).toBe("ws-1:abcdef1234567890");
    expect(data.rows[1].sessionId).toBe("");
    expect(data.rows[1].cells.workspace).toBe("checkout · chat can't be opened");
    expect(String(data.rows[0].cells.time)).toMatch(/Dec/);
  });
});

describe("churn", () => {
  it("stacks additions and deletions unsplit", () => {
    const { data } = build(CHURN_SOURCE, churnDetail(), "none");
    expect(data.value).toBe("+140");
    expect(data.context).toEqual(["−25 lines removed"]);
    expect(data.series.map((s) => s.label)).toEqual(["Added", "Removed"]);
    expect(data.days[0].values).toEqual({ added: 100, removed: 20 });
  });

  it("sums lines changed per repository when split", () => {
    const { data, extras } = build(CHURN_SOURCE, churnDetail(), "repository");
    expect(data.days.map((d) => d.values)).toEqual([{ "repo-shop": 120 }, { "repo-site": 45 }]);
    expect(extras.repositories[0].value).toBe("+100 −20");
  });
});

describe("tokens (fixtures until turn_usage lands)", () => {
  it("splits by model with a no-model bucket for unaccounted tokens", () => {
    const { data } = build(TOKENS_SOURCE, tokensDetail(), "model");
    expect(data.series).toEqual([
      { key: "haiku-5.5", label: "haiku-5.5" },
      { key: "opus-5.5", label: "opus-5.5" },
      { key: UNRECORDED_KEY, label: "No model recorded" },
    ]);
    expect(data.days[0].values).toEqual({ "opus-5.5": 700, [UNRECORDED_KEY]: 300 });
    expect(data.days[1].values).toEqual({ "opus-5.5": 600, "haiku-5.5": 400 });
  });

  it("marks the first day with per-turn usage", () => {
    const { data } = build(TOKENS_SOURCE, tokensDetail(), "model");
    expect(data.marker).toEqual({ date: "2026-12-02", label: "Per-turn usage starts" });
    expect(build(TOKENS_SOURCE, tokensDetail({ firstTurnUsageDate: null }), "model").data.marker).toBeUndefined();
  });

  it("labels the unaccounted bucket plainly for non-model splits", () => {
    const detail = tokensDetail({
      daily: [{ date: "2026-12-01", value: 10, splits: { claude_code: 4 } }],
    });
    const { data } = build(TOKENS_SOURCE, detail, "backend");
    expect(data.series.at(-1)).toEqual({ key: UNRECORDED_KEY, label: "Not recorded" });
  });

  it("names repositories when split by repository, with no bucket when all is accounted", () => {
    const detail = tokensDetail({
      daily: [{ date: "2026-12-01", value: 10, splits: { "repo-shop": 10 } }],
    });
    const { data } = build(TOKENS_SOURCE, detail, "repository");
    expect(data.series.map((s) => s.label)).toEqual(["seed-shop", "Removed repository"]);
  });

  it("fills the header, context and capped list", () => {
    const { data, extras } = build(TOKENS_SOURCE, tokensDetail(), "model");
    expect(data.value).toBe("2.0k");
    expect(data.context).toEqual(["1.5k in · 500 out · 900 cache reads", "80% reported by the backend, 20% estimated"]);
    expect(data.rows[0].cells).toMatchObject({ models: "opus-5.5", tokens: 1_200_000 });
    expect(data.rows[1].sessionId).toBe("");
    expect(extras).toMatchObject({ shown: 2, total: 9 });
  });
});
