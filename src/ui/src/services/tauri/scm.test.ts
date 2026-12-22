import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve({})));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { createReviewWorkspace } from "./scm";

beforeEach(() => invoke.mockClear());

describe("createReviewWorkspace", () => {
  const request = {
    repo_id: "r1",
    number: 7,
    prompt: null,
    note: null,
    backend_id: null,
    model: "opus",
    effort: null,
    input_values: null,
    skip_setup: false,
  };

  it("sends the request under the names the backend reads", async () => {
    await createReviewWorkspace({ repoId: "r1", number: 7, model: "opus" });
    expect(invoke).toHaveBeenCalledWith("create_review_workspace", { request });
  });

  it("can leave the setup script out", async () => {
    await createReviewWorkspace({ repoId: "r1", number: 7, model: "opus", skipSetup: true });
    expect(invoke).toHaveBeenCalledWith("create_review_workspace", {
      request: { ...request, skip_setup: true },
    });
  });

  it("goes to the paired server that owns the repository", async () => {
    await createReviewWorkspace({ repoId: "r1", number: 7, model: "opus" }, "c1");
    expect(invoke).toHaveBeenCalledWith("send_remote_command", {
      connectionId: "c1",
      method: "create_review_workspace",
      params: request,
    });
  });
});
