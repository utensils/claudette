import { expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn(() => Promise.resolve([])));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { listReviewChanges } from "./reviewState";

it("sends one call with only what the backend reads", async () => {
  const listed = { number: 7, head_sha: "abc", title: "not sent" };
  await listReviewChanges("r1", [listed, { number: 8 }]);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("list_review_changes", {
    repoId: "r1",
    pullRequests: [
      { number: 7, head_sha: "abc" },
      { number: 8, head_sha: null },
    ],
  });
});
