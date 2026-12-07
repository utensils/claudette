import { describe, expect, it } from "vitest";
import type { ScmSummary } from "../types/plugin";
import type { Workspace } from "../types/workspace";
import {
  baseBranchMap,
  bucketForWorkspace,
  isOnBaseBranch,
  computeStatusVisibleWorkspaces,
  countHiddenSleeping,
  filterSidebarWorkspaces,
  STATUS_BUCKET_ORDER,
  statusBucketGroupKey,
  type SidebarWorkspaceFilter,
} from "./sidebarJumpTargets";

function workspace(
  id: string,
  overrides: Partial<Workspace> = {},
): Workspace {
  return {
    id,
    repository_id: "repo-1",
    name: id,
    branch_name: id,
    worktree_path: `/tmp/${id}`,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    remote_connection_id: null,
    input_values: null,
    ...overrides,
  };
}

function summary(
  prState: ScmSummary["prState"],
  hasPr = true,
): ScmSummary {
  return { hasPr, prState, ciState: null, lastUpdated: 0 };
}

describe("bucketForWorkspace", () => {
  it("classifies archived workspaces first, regardless of PR state", () => {
    const ws = workspace("a", { status: "Archived" });
    const scm = { a: summary("open") };
    expect(bucketForWorkspace(ws, scm)).toBe("archived");
  });

  it("classifies by PR state when present", () => {
    expect(bucketForWorkspace(workspace("a"), { a: summary("merged") })).toBe("merged");
    expect(bucketForWorkspace(workspace("a"), { a: summary("closed") })).toBe("closed");
    expect(bucketForWorkspace(workspace("a"), { a: summary("draft") })).toBe("draft");
    expect(bucketForWorkspace(workspace("a"), { a: summary("open") })).toBe("in-review");
  });

  it("falls back to in-progress when there is no PR", () => {
    expect(bucketForWorkspace(workspace("a"), {})).toBe("in-progress");
    expect(
      bucketForWorkspace(workspace("a"), { a: summary(null, false) }),
    ).toBe("in-progress");
  });
});

describe("computeStatusVisibleWorkspaces", () => {
  // Order in STATUS_BUCKET_ORDER: merged, in-review, draft, in-progress, closed, archived.
  const merged = workspace("m1");
  const inReview1 = workspace("r1");
  const inReview2 = workspace("r2");
  const inProgress = workspace("p1");
  const archived = workspace("a1", { status: "Archived" });

  const scm: Record<string, ScmSummary> = {
    m1: summary("merged"),
    r1: summary("open"),
    r2: summary("open"),
    p1: summary(null, false),
  };

  it("concatenates non-collapsed buckets in STATUS_BUCKET_ORDER", () => {
    const out = computeStatusVisibleWorkspaces(
      [inProgress, inReview1, merged, inReview2, archived],
      scm,
      {},
    );
    // merged → in-review → in-progress → archived (closed and draft empty)
    expect(out.map((w) => w.id)).toEqual(["m1", "r1", "r2", "p1", "a1"]);
  });

  it("skips collapsed buckets entirely so badge numbers stay contiguous", () => {
    const collapsed = { [statusBucketGroupKey("in-review")]: true };
    const out = computeStatusVisibleWorkspaces(
      [merged, inReview1, inReview2, inProgress],
      scm,
      collapsed,
    );
    expect(out.map((w) => w.id)).toEqual(["m1", "p1"]);
  });

  it("empty buckets are simply omitted (no holes in the visible list)", () => {
    const out = computeStatusVisibleWorkspaces([merged, inProgress], scm, {});
    expect(out.map((w) => w.id)).toEqual(["m1", "p1"]);
  });

  it("STATUS_BUCKET_ORDER is the canonical render order", () => {
    expect(STATUS_BUCKET_ORDER).toEqual([
      "merged",
      "in-review",
      "draft",
      "in-progress",
      "closed",
      "archived",
    ]);
  });
});

const NO_BASE = { hideBaseBranch: false, baseBranchByRepo: new Map<string, string | null>() };

describe("filterSidebarWorkspaces", () => {
  const local = workspace("local-active");
  const archived = workspace("local-archived", { status: "Archived" });
  const remote = workspace("remote-row", { remote_connection_id: "conn-1" });
  const otherRepo = workspace("other-repo", { repository_id: "repo-2" });

  it("drops remote rows unconditionally", () => {
    const out = filterSidebarWorkspaces(
      [local, remote],
      { showArchived: true, hideSleeping: false, repoFilter: "all", ...NO_BASE },
    );
    expect(out.map((w) => w.id)).toEqual(["local-active"]);
  });

  it("hides archived rows until showArchived is on", () => {
    expect(
      filterSidebarWorkspaces(
        [local, archived],
        { showArchived: false, hideSleeping: false, repoFilter: "all", ...NO_BASE },
      ).map((w) => w.id),
    ).toEqual(["local-active"]);

    expect(
      filterSidebarWorkspaces(
        [local, archived],
        { showArchived: true, hideSleeping: false, repoFilter: "all", ...NO_BASE },
      ).map((w) => w.id),
    ).toEqual(["local-active", "local-archived"]);
  });

  it("hides sleeping rows only when hideSleeping is on", () => {
    const sleeping = workspace("local-sleeping", { sleeping: true });
    expect(
      filterSidebarWorkspaces(
        [local, sleeping],
        { showArchived: false, hideSleeping: false, repoFilter: "all", ...NO_BASE },
      ).map((w) => w.id),
    ).toEqual(["local-active", "local-sleeping"]);

    expect(
      filterSidebarWorkspaces(
        [local, sleeping],
        { showArchived: false, hideSleeping: true, repoFilter: "all", ...NO_BASE },
      ).map((w) => w.id),
    ).toEqual(["local-active"]);
  });

  it("scopes to a single repo when a repoFilter is set", () => {
    const out = filterSidebarWorkspaces(
      [local, otherRepo],
      { showArchived: false, hideSleeping: false, repoFilter: ["repo-2"], ...NO_BASE },
    );
    expect(out.map((w) => w.id)).toEqual(["other-repo"]);
  });

  it("keeps every picked project when several are selected", () => {
    const third = workspace("third-repo", { repository_id: "repo-3" });
    const out = filterSidebarWorkspaces(
      [local, otherRepo, third],
      { showArchived: false, hideSleeping: false, repoFilter: ["repo-1", "repo-3"], ...NO_BASE },
    );
    expect(out.map((w) => w.id)).toEqual(["local-active", "third-repo"]);
  });

  it("hides workspaces on their repo's base branch only when hideBaseBranch is on", () => {
    // Real repos: base_branch is a null-by-default remote-tracking
    // override ("origin/main"); the detected default lives in the store's
    // defaultBranches.
    const repos = [
      { id: "repo-1", base_branch: null },
      { id: "repo-2", base_branch: "origin/main" },
      { id: "repo-3", base_branch: null },
    ];
    const defaultBranches = { "repo-1": "main" };
    const rows = [
      workspace("detected-main", { branch_name: "main" }),
      workspace("feature", { branch_name: "feature/x" }),
      workspace("override-main", { repository_id: "repo-2", branch_name: "main" }),
      workspace("override-other", { repository_id: "repo-2", branch_name: "origin" }),
      workspace("unknown-base", { repository_id: "repo-3", branch_name: "main" }),
    ];
    const base = {
      showArchived: false,
      hideSleeping: false,
      repoFilter: "all" as const,
      baseBranchByRepo: baseBranchMap(repos, defaultBranches),
    };
    expect(
      filterSidebarWorkspaces(rows, { ...base, hideBaseBranch: false }).map((w) => w.id),
    ).toHaveLength(5);
    // repo-3 has neither a detected default nor an override, so its "main" stays.
    expect(
      filterSidebarWorkspaces(rows, { ...base, hideBaseBranch: true }).map((w) => w.id),
    ).toEqual(["feature", "override-other", "unknown-base"]);
  });

  it("matches a base branch with or without its remote prefix", () => {
    expect(isOnBaseBranch("main", "main")).toBe(true);
    expect(isOnBaseBranch("main", "origin/main")).toBe(true);
    expect(isOnBaseBranch("main", "refs/remotes/upstream/main")).toBe(true);
    expect(isOnBaseBranch("release/1.0", "origin/release/1.0")).toBe(true);
    expect(isOnBaseBranch("origin", "origin/main")).toBe(false);
    expect(isOnBaseBranch("feature/main", "origin/main")).toBe(false);
  });
});

describe("countHiddenSleeping", () => {
  const awake = workspace("awake");
  const asleep = workspace("asleep", { sleeping: true });
  const asleepOther = workspace("asleep-other", { sleeping: true, repository_id: "repo-2" });
  const asleepRemote = workspace("asleep-remote", { sleeping: true, remote_connection_id: "conn-1" });
  const all = [awake, asleep, asleepOther, asleepRemote];
  const hide: SidebarWorkspaceFilter = { showArchived: false, hideSleeping: true, repoFilter: "all", ...NO_BASE };

  it("is zero while sleeping rows are shown", () => {
    expect(countHiddenSleeping(all, { ...hide, hideSleeping: false })).toBe(0);
  });

  it("counts local sleeping rows the filter hides, never remote ones", () => {
    expect(countHiddenSleeping(all, hide)).toBe(2);
  });

  it("counts one repo's group, and respects the repo filter", () => {
    expect(countHiddenSleeping(all, hide, "repo-1")).toBe(1);
    expect(countHiddenSleeping(all, { ...hide, repoFilter: ["repo-2"] })).toBe(1);
  });
});
