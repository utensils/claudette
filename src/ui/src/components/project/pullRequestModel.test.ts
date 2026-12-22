import { describe, expect, it } from "vitest";
import type { PullRequest } from "../../types/plugin";
import {
  EMPTY_QUERY,
  authoredBy,
  checksSummary,
  filterPullRequests,
  isSignInError,
  isWebUrl,
  labelColor,
  labelOptions,
  personOptions,
  pullRequestPeople,
  reviewSummary,
} from "./pullRequestModel";

/** A row as the release before labels and review status cached it, after the
 *  backend has filled in its empty defaults. */
const OLD_ROW: PullRequest = {
  number: 42,
  title: "Fix",
  url: "https://github.com/o/r/pull/42",
  state: "open",
  author: "octocat",
  branch: "fix",
  base: "main",
  draft: false,
  ci_status: "pending",
  labels: [],
  assignees: [],
  requested_reviewers: [],
  latest_reviews: [],
  review_decision: null,
  additions: null,
  deletions: null,
  updated_at: null,
  head_sha: null,
  is_fork: null,
  failing_checks: null,
};

const pr = (over: Partial<PullRequest>): PullRequest => ({
  ...OLD_ROW,
  updated_at: "2026-12-01T00:00:00Z",
  ...over,
});

const review = (login: string, state: "APPROVED" | "CHANGES_REQUESTED" | "COMMENTED") => ({
  login,
  state,
  submitted_at: "2026-12-01T00:00:00Z",
});

describe("filters", () => {
  const prs = [
    pr({
      number: 12,
      title: "Retry uploads",
      branch: "fix/upload",
      author: "Mira",
      labels: [{ name: "bug", color: "ff0000" }],
      requested_reviewers: [{ login: "jonas", name: null, kind: "user" }],
    }),
    pr({ number: 7, title: "Docs", branch: "docs/x", author: "tess", assignees: ["jonas"] }),
  ];
  const numbers = (query: Partial<typeof EMPTY_QUERY>) =>
    filterPullRequests(prs, { ...EMPTY_QUERY, ...query }).map((p) => p.number);

  it("searches title, number and branch", () => {
    expect(numbers({ search: "retry" })).toEqual([12]);
    expect(numbers({ search: "#7" })).toEqual([7]);
    expect(numbers({ search: "12" })).toEqual([12]);
    expect(numbers({ search: "docs/" })).toEqual([7]);
  });

  it("filters by label and by a person in any role", () => {
    expect(numbers({ label: "bug" })).toEqual([12]);
    expect(numbers({ person: "jonas" })).toEqual([12, 7]);
    expect(numbers({ person: "mira", label: "bug" })).toEqual([12]);
    expect(numbers({ person: "tess", label: "bug" })).toEqual([]);
  });

  it("matches the author for Mine regardless of case", () => {
    expect(authoredBy(prs, "mira").map((p) => p.number)).toEqual([12]);
  });

  it("offers each label and person once, and copes with old rows", () => {
    expect(labelOptions([...prs, OLD_ROW])).toEqual(["bug"]);
    expect(personOptions([...prs, OLD_ROW]).map((p) => p.value)).toEqual([
      "jonas",
      "mira",
      "octocat",
      "tess",
    ]);
  });
});

describe("people", () => {
  it("lists each person once, with a re-request over an earlier verdict", () => {
    const { author, others } = pullRequestPeople(
      pr({
        author: "mira",
        assignees: ["jonas", "lucie", "mira"],
        latest_reviews: [review("jonas", "CHANGES_REQUESTED"), review("Me", "APPROVED")],
        requested_reviewers: [{ login: "jonas", name: null, kind: "user" }],
      }),
      "me",
    );
    expect(author).toMatchObject({ name: "mira", state: "author", isYou: false });
    expect(others.map((p) => [p.name, p.state, p.isYou])).toEqual([
      ["jonas", "requested", false],
      ["Me", "approved", true],
      ["lucie", "assigned", false],
    ]);
  });
});

describe("reviewSummary", () => {
  it("says nothing about an old row", () => {
    expect(reviewSummary(OLD_ROW, "me", false)).toBeNull();
  });

  it("puts a draft, then a request of you, first", () => {
    expect(reviewSummary(pr({ draft: true }), "me", true)).toEqual({ kind: "draft" });
    const asked = pr({
      requested_reviewers: [{ login: "ME", name: null, kind: "user" }],
      latest_reviews: [review("jonas", "APPROVED")],
    });
    expect(reviewSummary(asked, "me", false)).toEqual({ kind: "your_review", approvals: 1 });
    // A request to one of your teams only shows in the provider's queue.
    expect(reviewSummary(pr({}), "me", true)).toEqual({ kind: "your_review", approvals: 0 });
  });

  it("reports who asked for changes", () => {
    expect(
      reviewSummary(
        pr({
          review_decision: "CHANGES_REQUESTED",
          latest_reviews: [review("me", "CHANGES_REQUESTED")],
        }),
        "me",
        false,
      ),
    ).toMatchObject({ kind: "changes_requested", by: "me", byYou: true });
  });

  it("covers approved, waiting, required and nothing yet", () => {
    expect(reviewSummary(pr({ latest_reviews: [review("a", "APPROVED")] }), null, false)).toEqual({
      kind: "approved",
      approvals: 1,
    });
    expect(
      reviewSummary(
        pr({ requested_reviewers: [{ login: "o/core", name: "Core", kind: "team" }] }),
        null,
        false,
      ),
    ).toEqual({ kind: "waiting", from: [{ name: "Core", isYou: false }] });
    expect(reviewSummary(pr({ review_decision: "REVIEW_REQUIRED" }), null, false)).toEqual({
      kind: "review_required",
      approvals: 0,
      commenters: [],
    });
    expect(reviewSummary(pr({}), null, false)).toEqual({ kind: "none" });
  });
});

describe("reviews that aren't reported (GitLab) or are empty (GitHub)", () => {
  // The GitLab list names reviewers, reviewed or not, and nothing about reviews.
  const gitlab = pr({
    latest_reviews: undefined,
    requested_reviewers: [{ login: "jonas", name: null, kind: "user" }],
  });

  it("claims no approvals, waiting or request without review data", () => {
    expect(reviewSummary(gitlab, "me", false)).toEqual({
      kind: "reviewers",
      from: [{ name: "jonas", isYou: false }],
    });
    expect(reviewSummary(gitlab, "jonas", false)).toEqual({ kind: "you_reviewer" });
    expect(reviewSummary(gitlab, "me", true)).toEqual({ kind: "you_reviewer" });
    expect(reviewSummary({ ...gitlab, requested_reviewers: [] }, "me", false)).toBeNull();
    expect(pullRequestPeople(gitlab, "me").others[0].state).toBe("reviewer");
  });

  it("does claim them for an empty list", () => {
    const github = { ...gitlab, latest_reviews: [] };
    expect(reviewSummary(github, "me", false)).toMatchObject({ kind: "waiting" });
    expect(reviewSummary(github, "jonas", false)).toEqual({ kind: "your_review", approvals: 0 });
    expect(pullRequestPeople(github, "me").others[0].state).toBe("requested");
  });

  it("says who commented when nobody gave a verdict", () => {
    const commented = pr({ latest_reviews: [review("ines", "COMMENTED")] });
    expect(reviewSummary(commented, "me", false)).toEqual({
      kind: "commented",
      commenters: [{ name: "ines", isYou: false }],
    });
  });
});

describe("isWebUrl", () => {
  it("passes only http and https", () => {
    expect(isWebUrl("https://example.com/1")).toBe(true);
    expect(isWebUrl("HTTP://example.com/1")).toBe(true);
    for (const bad of ["javascript:alert(1)", "file:///etc/passwd", "claudette://x", ""]) {
      expect(isWebUrl(bad)).toBe(false);
    }
  });
});

describe("checksSummary", () => {
  it("shows a failing count while the rollup is still pending", () => {
    expect(checksSummary(pr({ ci_status: "pending", failing_checks: 2 }))).toEqual({
      kind: "failing",
      count: 2,
    });
    expect(checksSummary(pr({ ci_status: null, failing_checks: 0 }))).toBeNull();
    expect(checksSummary(OLD_ROW)).toEqual({ kind: "pending" });
  });
});

describe("labelColor", () => {
  it("passes only plain hex", () => {
    expect(labelColor("a2eeef")).toBe(`#${"a2eeef"}`);
    expect(labelColor(`#${"FFF"}`)).toBe(`#${"FFF"}`);
    for (const bad of ["", "red", "ffff", "000000;background:url(x)", "var(--x)", undefined]) {
      expect(labelColor(bad)).toBeNull();
    }
  });
});

describe("isSignInError", () => {
  it("recognises the runtime's sign-in failure and nothing looser", () => {
    expect(isSignInError("CLI tool 'gh' is not authenticated")).toBe(true);
    expect(isSignInError("Operation timed out")).toBe(false);
    expect(isSignInError(null)).toBe(false);
  });
});
