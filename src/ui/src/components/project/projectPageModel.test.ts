import { describe, expect, it } from "vitest";
import type { AgentStatusState } from "../../utils/agentStatusState";
import type { DashboardEntry } from "../dashboard/dashboardModel";
import { pullRequestCountLabel, stripEntries, stripNeedsYouCount } from "./projectPageModel";

function entries(...statuses: AgentStatusState[]): DashboardEntry[] {
  return statuses.map((status, i) => ({
    id: `w${i}`,
    name: `ws-${i}`,
    branch: `b-${i}`,
    repoId: "r1",
    repoName: "alpha",
    status,
    lastUsed: "2026-01-01T00:00:00Z",
  }));
}

const statuses = (list: readonly DashboardEntry[]) => list.map((e) => e.status);

describe("stripEntries", () => {
  it("tops up with others to the cap", () => {
    const list = entries("needs-you", "running", "done", "idle", "idle", "sleeping");
    expect(statuses(stripEntries(list, false))).toEqual(["needs-you", "running", "done", "idle"]);
  });

  it("puts plans with needs-you ahead of running and cuts none of the urgent", () => {
    // Dashboard order: needs-you, running, plan, done.
    const list = entries("needs-you", "needs-you", "running", "running", "plan", "plan", "done");
    const shown = stripEntries(list, false);
    expect(statuses(shown)).toEqual(["needs-you", "needs-you", "plan", "plan", "running", "running"]);
    expect(shown.map((e) => e.id)).toEqual(["w0", "w1", "w4", "w5", "w2", "w3"]);
    expect(stripNeedsYouCount(list)).toBe(4);
    expect(statuses(stripEntries(list, true)).at(-1)).toBe("done");
  });

  it("shows everything when expanded", () => {
    const list = entries("idle", "idle", "idle", "idle", "idle");
    expect(stripEntries(list, false)).toHaveLength(4);
    expect(stripEntries(list, true)).toHaveLength(5);
  });
});

describe("pullRequestCountLabel", () => {
  const payload = (n: number, extra: { unsupported?: boolean; error?: string; hit_limit?: boolean } = {}) => ({
    pull_requests: Array.from({ length: n }),
    unsupported: extra.unsupported ?? false,
    error: extra.error ?? null,
    hit_limit: extra.hit_limit,
  });

  it("is unknown until a usable payload arrives", () => {
    expect(pullRequestCountLabel(undefined)).toBeUndefined();
    expect(pullRequestCountLabel(payload(0, { unsupported: true }))).toBeUndefined();
    expect(pullRequestCountLabel(payload(0, { error: "boom" }))).toBeUndefined();
  });

  it("marks the count as a floor when the backend hit its limit", () => {
    expect(pullRequestCountLabel(payload(50, { hit_limit: true }))).toBe("50+");
    // A row the backend couldn't read is missing from the list.
    expect(pullRequestCountLabel(payload(49, { hit_limit: true }))).toBe("49+");
    expect(pullRequestCountLabel(payload(50, { hit_limit: false }))).toBe("50");
  });

  it("falls back to the count for payloads without hit_limit", () => {
    expect(pullRequestCountLabel(payload(0))).toBe("0");
    expect(pullRequestCountLabel(payload(14))).toBe("14");
    expect(pullRequestCountLabel(payload(3, { error: "stale" }))).toBe("3");
    expect(pullRequestCountLabel(payload(50))).toBe("50+");
  });
});
