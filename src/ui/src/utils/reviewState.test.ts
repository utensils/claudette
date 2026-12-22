import { describe, expect, it } from "vitest";
import type { WorkspaceScmLink } from "../types/plugin";
import type { ReviewRun, ReviewRunState } from "../types/reviewState";
import type { Workspace } from "../types/workspace";
import {
  activeReview,
  lastArchivedReview,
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
    expect(workspaceOnPrBranch(pr, [mine], "r1")?.id).toBe("w");
    expect(workspaceOnPrBranch({ ...pr, branch: "dev" }, [mine], "r1")).toBeNull();
    expect(workspaceOnPrBranch(pr, [mine], "r2")).toBeNull();
    const archived = { ...mine, status: "Archived" as const };
    expect(workspaceOnPrBranch(pr, [archived], "r1")).toBeNull();
  });

  it.each([true, null, undefined])("treats is_fork %s as a fork", (is_fork) => {
    expect(workspaceOnPrBranch({ branch: "main", is_fork }, [mine], "r1")).toBeNull();
  });
});
