import { describe, expect, it } from "vitest";
import { keptWorktreePath } from "./keptWorktree";

describe("keptWorktreePath", () => {
  it("reads the path a host reports, and nothing from one that doesn't", () => {
    expect(keptWorktreePath({ kept_worktree_path: "/wt/a" })).toBe("/wt/a");
    expect(keptWorktreePath({ kept_worktree_path: null })).toBeNull();
    expect(keptWorktreePath(null)).toBeNull();
  });
});
