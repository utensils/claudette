import { beforeEach, describe, expect, it, vi } from "vitest";

const backend = vi.hoisted(() => ({ createReviewWorkspace: vi.fn() }));
vi.mock("../../services/tauri/scm", () => backend);

import { useAppStore } from "../../stores/useAppStore";
import type { ReviewWorkspaceResult, WorkspaceScmLink } from "../../types/plugin";
import { startReview } from "./startReview";

function result(number: number, over: Partial<ReviewWorkspaceResult> = {}): ReviewWorkspaceResult {
  const id = `ws-${number}`;
  return {
    outcome: "created",
    workspace: {
      id,
      repository_id: "repo-1",
      name: `review-${number}`,
      branch_name: `review-${number}`,
      worktree_path: `/tmp/review-${number}`,
      status: "Active",
      agent_status: "Idle",
      status_line: "",
      created_at: "2026-12-22 12:00:00",
      sort_order: 0,
      input_values: null,
    },
    default_session_id: `s-${number}`,
    is_fork: false,
    head_sha: "a".repeat(40),
    link: link(number),
    setup_result: null,
    setup_skipped: false,
    prompt_source: "default",
    model: null,
    backend_id: null,
    ...over,
  };
}

function link(number: number, over: Partial<WorkspaceScmLink> = {}): WorkspaceScmLink {
  return {
    workspace_id: `ws-${number}`,
    repo_id: "repo-1",
    kind: "pr",
    number,
    url: "",
    title: "",
    created_at: "2026-12-22 12:00:00",
    purpose: "review",
    ...over,
  };
}

/** One promise per call, resolved by hand. */
function deferredCalls() {
  const calls: { resolve: (r: ReviewWorkspaceResult) => void; reject: (e: unknown) => void }[] = [];
  backend.createReviewWorkspace.mockImplementation(
    () => new Promise((resolve, reject) => calls.push({ resolve, reject })),
  );
  return calls;
}

const launches = () => useAppStore.getState().reviewLaunches;

beforeEach(() => {
  backend.createReviewWorkspace.mockReset();
  useAppStore.setState({
    reviewLaunches: {},
    reviewSetupSkipped: {},
    workspaces: [],
    workspaceScmLinks: {},
    selectedWorkspaceId: null,
  });
});

describe("startReview", () => {
  it("is pending at once, and a second click in the same tick starts nothing", async () => {
    const calls = deferredCalls();
    const first = startReview({ repoId: "repo-1", number: 1 });
    void startReview({ repoId: "repo-1", number: 1, note: "from the panel" });
    expect(launches()["repo-1#1"]).toEqual({ status: "pending" });
    expect(backend.createReviewWorkspace).toHaveBeenCalledTimes(1);
    calls[0].resolve(result(1));
    await first;
    expect(launches()).toEqual({});
  });

  it("adds the workspace and its link without selecting anything", async () => {
    backend.createReviewWorkspace.mockResolvedValue(result(1, { setup_skipped: true }));
    await startReview({ repoId: "repo-1", number: 1 });
    const s = useAppStore.getState();
    expect(s.workspaces.map((w) => w.id)).toEqual(["ws-1"]);
    expect(s.workspaceScmLinks["ws-1"].number).toBe(1);
    expect(s.reviewSetupSkipped).toEqual({ "ws-1": true });
    expect(s.selectedWorkspaceId).toBeNull();
  });

  it("keeps a link an event already updated", async () => {
    useAppStore.getState().setWorkspaceScmLink(link(1, { title: "from the event" }));
    backend.createReviewWorkspace.mockResolvedValue(result(1));
    await startReview({ repoId: "repo-1", number: 1 });
    expect(useAppStore.getState().workspaceScmLinks["ws-1"].title).toBe("from the event");
  });

  it("says why when a busy workspace is left alone, and keeps what was asked", async () => {
    backend.createReviewWorkspace.mockResolvedValue(
      result(1, { outcome: "already_running" }),
    );
    const args = { repoId: "repo-1", number: 1, note: "n", model: "m", backendId: "b" };
    await startReview(args);
    expect(launches()["repo-1#1"]).toMatchObject({
      status: "failed",
      failure: { kind: "busy" },
      args,
    });
  });

  it.each(["running", "waiting"] as const)(
    "says nothing when what is busy is a %s review",
    async (state) => {
      const review_run = {
        chat_session_id: "s-1",
        state,
        head_sha: "a".repeat(40),
        started_at: "2026-12-22T12:00:00Z",
        ended_at: null,
      };
      useAppStore.getState().setWorkspaceScmLink(link(1, { review_run }));
      backend.createReviewWorkspace.mockResolvedValue(
        result(1, { outcome: "already_running" }),
      );
      await startReview({ repoId: "repo-1", number: 1 });
      expect(launches()).toEqual({});
    },
  );

  it("does not put an older answer over a row an event delivered", async () => {
    const newer = {
      ...result(1).workspace,
      name: "renamed",
      code_trust: "untrusted" as const,
      remote_connection_id: null,
    };
    useAppStore.getState().addWorkspace(newer);
    backend.createReviewWorkspace.mockResolvedValue(result(1));
    await startReview({ repoId: "repo-1", number: 1 });
    expect(useAppStore.getState().workspaces[0]).toMatchObject({
      name: "renamed",
      code_trust: "untrusted",
    });
  });

  it("runs three at once, and one failing leaves the others alone", async () => {
    const calls = deferredCalls();
    const all = [1, 2, 3].map((number) => startReview({ repoId: "repo-1", number }));
    expect(backend.createReviewWorkspace).toHaveBeenCalledTimes(3);
    calls[1].reject("no network");
    await all[1];
    expect(launches()["repo-1#2"]).toMatchObject({
      status: "failed",
      failure: { kind: "error", message: "no network" },
    });
    expect(launches()["repo-1#1"]).toEqual({ status: "pending" });
    calls[0].resolve(result(1));
    calls[2].resolve(result(3));
    await Promise.all(all);
    expect(Object.keys(launches())).toEqual(["repo-1#2"]);
  });

  it("keeps what was asked, so trying again asks the same", async () => {
    backend.createReviewWorkspace.mockRejectedValueOnce(new Error("unusable model"));
    const args = { repoId: "repo-1", number: 1, note: "n", model: "m", backendId: "b" };
    await startReview(args);
    expect(launches()["repo-1#1"]).toEqual({
      status: "failed",
      failure: { kind: "error", message: "unusable model" },
      args,
      failedAt: expect.any(Number),
    });
    backend.createReviewWorkspace.mockResolvedValue(result(1));
    await startReview(args);
    expect(backend.createReviewWorkspace).toHaveBeenLastCalledWith(args);
    expect(launches()).toEqual({});
  });
});
