import { describe, expect, it } from "vitest";
import {
  DECISIONS_LIMIT,
  currentRepositoryId,
  decisionsFilter,
  formatDecisionDate,
} from "./decisionsModel";

describe("decisionsFilter", () => {
  it("sends only the limit when nothing is filtered", () => {
    expect(decisionsFilter({ status: null, repositoryId: null })).toEqual({ limit: DECISIONS_LIMIT });
  });
  it("passes status and repository to the backend", () => {
    expect(decisionsFilter({ status: "accepted", repositoryId: "r1" })).toEqual({
      limit: DECISIONS_LIMIT,
      status: "accepted",
      repository_id: "r1",
    });
  });
});

describe("formatDecisionDate", () => {
  const now = new Date("2026-12-09T12:00:00Z");
  it("omits the year within this year", () => {
    expect(formatDecisionDate("2026-11-21T12:00:00Z", "en", now)).toBe("Nov 21");
  });
  it("adds the year otherwise", () => {
    expect(formatDecisionDate("2025-11-21T12:00:00Z", "en", now)).toBe("Nov 21, 2025");
  });
  it("is empty for text that is not a date", () => {
    expect(formatDecisionDate("soon", "en", now)).toBe("");
  });
});

describe("currentRepositoryId", () => {
  const workspaces = [{ id: "w1", repository_id: "r1" }];
  it("prefers the open workspace's repository", () => {
    expect(currentRepositoryId("w1", "r9", workspaces)).toBe("r1");
  });
  it("falls back to the selected repository, then null", () => {
    expect(currentRepositoryId(null, "r9", workspaces)).toBe("r9");
    expect(currentRepositoryId("gone", null, workspaces)).toBeNull();
  });
});
