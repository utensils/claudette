import { describe, expect, it } from "vitest";
import type { WorkspaceScmLink } from "../types/plugin";
import type { ReviewRun, ReviewRunState } from "../types/reviewState";
import type { Workspace } from "../types/workspace";
import {
  activeReview,
  lastArchivedReview,
  type PrRelationInput,
  pullRequestRelation,
  reviewedAtMs,
  reviewProgress,
  workspaceOnPrBranch,
} from "./reviewState";

function link(id: string, over: Partial<WorkspaceScmLink> = {}): WorkspaceScmLink {
  return {
    workspace_id: id,
    repo_id: "r1",
    kind: "pr",
    number: 7,
    url: "u",
    title: "t",
    created_at: "2026-12-18 09:00:00",
    purpose: "review",
    reviewed_sha: "a",
    reviewed_at: "2026-12-18 10:00:00",
    review_head_sha: "a",
    ...over,
  };
}

function workspace(id: string, over: Partial<Workspace> = {}): Workspace {
  return {
    id,
    repository_id: "r1",
    name: id,
    branch_name: id,
    worktree_path: null,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
    ...over,
  };
}

function run(state: ReviewRunState): ReviewRun {
  return {
    chat_session_id: "s",
    state,
    head_sha: "a",
    started_at: "2026-12-18T09:59:00.000Z",
    ended_at: null,
  };
}

const byId = (...links: WorkspaceScmLink[]) =>
  Object.fromEntries(links.map((l) => [l.workspace_id, l]));

describe("reviewProgress", () => {
  it.each(["running", "waiting", "stopped", "failed", "finished"] as const)(
    "reports a %s run as such, even for a commit an earlier review finished",
    (state) => {
      expect(reviewProgress(link("w", { review_run: run(state) }))).toBe(state);
    },
  );

  it("tells a review the app was closed on from a finished one", () => {
    expect(reviewProgress(link("w"))).toBe("finished");
    expect(reviewProgress(link("w", { reviewed_sha: null }))).toBe("failed");
    expect(reviewProgress(link("w", { review_head_sha: "b" }))).toBe("failed");
  });

  it("does not take an older finished run for the one that was started since", () => {
    const moved = link("w", { review_head_sha: "b", review_run: run("finished") });
    expect(reviewProgress(moved)).toBe("failed");
  });

  it("does not guess for a backend that doesn't say", () => {
    expect(reviewProgress(link("w", { review_head_sha: undefined }))).toBeNull();
  });
});

it("reads the backend's time as UTC", () => {
  expect(reviewedAtMs(link("w"))).toBe(Date.UTC(2026, 11, 18, 10));
  expect(reviewedAtMs({ reviewed_at: null })).toBeNull();
  expect(reviewedAtMs({ reviewed_at: "nonsense" })).toBeNull();
});

describe("activeReview", () => {
  it("finds the active review workspace, not a work one or another PR's", () => {
    const links = byId(
      link("old"),
      link("work", { purpose: "work" }),
      link("legacy", { purpose: undefined }),
      link("issue", { kind: "issue" }),
      link("other-pr", { number: 8 }),
      link("other-repo", { repo_id: "r2" }),
      link("now"),
    );
    const workspaces = Object.keys(links).map((id) =>
      workspace(id, id === "old" ? { status: "Archived" } : {}),
    );
    expect(activeReview(links, workspaces, "r1", 7)?.workspace.id).toBe("now");
    expect(activeReview(links, workspaces, "r1", 9)).toBeNull();
  });
});

describe("lastArchivedReview", () => {
  const archived = (...ids: string[]) =>
    ids.map((id) => workspace(id, { status: "Archived" }));

  it("picks the latest finished review, not the newest workspace", () => {
    const links = byId(
      link("a", { created_at: "2026-12-19 00:00:00" }),
      link("b", { reviewed_at: "2026-12-20 10:00:00" }),
      link("unfinished", {
        created_at: "2026-12-21 00:00:00",
        reviewed_sha: null,
        reviewed_at: null,
      }),
    );
    const workspaces = archived("a", "b", "unfinished");
    expect(lastArchivedReview(links, workspaces, "r1", 7)?.workspace_id).toBe("b");
  });

  it("falls back to the newer workspace on a tie, in any order", () => {
    const older = link("z");
    const newer = link("a", { created_at: "2026-12-18 09:30:00" });
    for (const links of [byId(older, newer), byId(newer, older)]) {
      const found = lastArchivedReview(links, archived("a", "z"), "r1", 7);
      expect(found?.workspace_id).toBe("a");
    }
  });

  it("ignores active and deleted workspaces", () => {
    const links = byId(link("active"), link("deleted"));
    expect(lastArchivedReview(links, [workspace("active")], "r1", 7)).toBeNull();
  });
});

describe("workspaceOnPrBranch", () => {
  const mine = workspace("w", { branch_name: "main" });

  it("matches a same-repository pull request by its branch", () => {
    const pr = { branch: "main", is_fork: false };
    expect(workspaceOnPrBranch(pr, [mine], {}, "r1")?.id).toBe("w");
    expect(workspaceOnPrBranch({ ...pr, branch: "dev" }, [mine], {}, "r1")).toBeNull();
    expect(workspaceOnPrBranch(pr, [mine], {}, "r2")).toBeNull();
    const archived = { ...mine, status: "Archived" as const };
    expect(workspaceOnPrBranch(pr, [archived], {}, "r1")).toBeNull();
  });

  // The agent or the user can check the pull request's branch out there.
  it("never takes the review worktree for your own workspace", () => {
    const pr = { branch: "main", is_fork: false };
    expect(workspaceOnPrBranch(pr, [mine], byId(link("w")), "r1")).toBeNull();
    const work = byId(link("w", { purpose: "work" }));
    expect(workspaceOnPrBranch(pr, [mine], work, "r1")?.id).toBe("w");
  });

  it.each([true, null, undefined])("treats is_fork %s as a fork", (is_fork) => {
    expect(workspaceOnPrBranch({ branch: "main", is_fork }, [mine], {}, "r1")).toBeNull();
  });
});

describe("pullRequestRelation", () => {
  const review = workspace("review", { branch_name: "review-7" });
  const own = workspace("own", { branch_name: "feature" });

  /** A finished review of the current head, unless told otherwise. */
  function relation(over: Partial<PrRelationInput> = {}) {
    return pullRequestRelation({
      pr: { number: 7, branch: "feature", is_fork: false, head_sha: "a" },
      repoId: "r1",
      workspaces: [review],
      links: byId(link("review")),
      sessionsByWorkspace: {},
      changes: [],
      ...over,
    });
  }
  const pr = (over: Partial<PrRelationInput["pr"]>): PrRelationInput["pr"] => ({
    number: 7,
    branch: "feature",
    is_fork: false,
    head_sha: "a",
    ...over,
  });

  it("puts a question first, whatever else is true", () => {
    const sessionsByWorkspace = {
      review: [{ needs_attention: false }, { needs_attention: true }],
    };
    for (const state of ["running", "finished", "failed"] as const) {
      const links = byId(link("review", { review_run: run(state) }));
      const workspaces = [own, review];
      expect(relation({ links, workspaces, sessionsByWorkspace }).kind).toBe("needs_you");
    }
  });

  it("shows a review under way before your own workspace", () => {
    const workspaces = [own, review];
    const at = (state: ReviewRunState) =>
      relation({ workspaces, links: byId(link("review", { review_run: run(state) })) });
    expect(at("running")).toMatchObject({
      kind: "reviewing",
      startedAt: "2026-12-18T09:59:00.000Z",
    });
    expect(at("waiting").kind).toBe("needs_you");
    for (const state of ["finished", "stopped", "failed"] as const) {
      expect(at(state)).toEqual({ kind: "own_workspace", workspace: own });
    }
  });

  it("finds your own workspace by its link as well, for a fork too", () => {
    const linked = [workspace("old"), workspace("new")];
    const links = byId(
      link("old", { purpose: "work", created_at: "2026-12-01 00:00:00" }),
      link("new", { purpose: undefined }),
    );
    const found = relation({ workspaces: linked, links, pr: pr({ is_fork: true }) });
    expect(found).toMatchObject({ kind: "own_workspace", workspace: { id: "new" } });
  });

  it.each(["stopped", "failed"] as const)(
    "says a re-review was %s instead of showing the one before it",
    (state) => {
      const links = byId(link("review", { review_run: run(state), review_head_sha: "b" }));
      expect(relation({ links })).toMatchObject({ kind: "unfinished", state });
    },
  );

  it("never offers a first review while a review workspace is active", () => {
    const silent = { review_head_sha: undefined };
    const unknown = byId(link("review", { ...silent, reviewed_sha: null }));
    expect(relation({ links: unknown }).kind).toBe("review_unknown");
    expect(relation({ links: byId(link("review", silent)) }).kind).toBe("reviewed");
  });

  it("says nothing is new only when it knows the head", () => {
    expect(relation()).toMatchObject({ kind: "reviewed", upToDate: true });
    expect(relation({ pr: pr({ head_sha: "A" }) }).kind).toBe("reviewed");
    expect(relation({ pr: pr({ head_sha: null }) })).toMatchObject({
      kind: "reviewed",
      upToDate: false,
    });
  });

  it("counts new commits only from an answer about these two commits", () => {
    const base = { workspace_id: "review", number: 7, reviewed_sha: "a", head_sha: "b" };
    const counted = { ...base, status: "counted" as const, count: 3 };
    const count = (...changes: PrRelationInput["changes"]) =>
      relation({ pr: pr({ head_sha: "b" }), changes });
    expect(count(counted)).toMatchObject({ kind: "new_commits", count: 3 });
    for (const changes of [
      [],
      [{ ...base, status: "not_countable" as const }],
      [{ ...base, status: "unknown" as const }],
      [{ ...counted, reviewed_sha: "x" }],
      [{ ...counted, head_sha: "x" }],
      [{ ...counted, workspace_id: "x" }],
    ]) {
      expect(count(...changes)).toMatchObject({ kind: "new_commits", count: null });
    }
  });

  it("remembers an archived review, then one on the provider", () => {
    const workspaces = [workspace("review", { status: "Archived" })];
    const latest_reviews = [
      { login: "Me", state: "APPROVED" as const, submitted_at: "2026-12-19T08:00:00Z" },
    ];
    const reviewed = { pr: pr({ latest_reviews }), currentUser: "me" };
    expect(relation({ workspaces, ...reviewed })).toMatchObject({
      kind: "reviewed_before",
      link: { workspace_id: "review" },
      atMs: Date.UTC(2026, 11, 18, 10),
    });
    expect(relation({ workspaces: [], ...reviewed })).toEqual({
      kind: "reviewed_before",
      link: null,
      atMs: Date.UTC(2026, 11, 19, 8),
    });
  });

  it("is not reviewed otherwise, nor by someone else's review", () => {
    const latest_reviews = [
      { login: "them", state: "APPROVED" as const, submitted_at: null },
    ];
    for (const currentUser of ["me", null]) {
      const none = { workspaces: [], links: {}, pr: pr({ latest_reviews }), currentUser };
      expect(relation(none)).toEqual({ kind: "not_reviewed" });
    }
  });
});
