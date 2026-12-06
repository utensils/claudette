import { describe, expect, it } from "vitest";
import { deletionLoss } from "./deletionLoss";

describe("deletionLoss", () => {
  it("counts commits off the base branch and each uncommitted file once", () => {
    const loss = deletionLoss({
      files: [],
      merge_base: "abc",
      commits: [
        { hash: "1", short_hash: "1", subject: "a", author: "x", date: "", files: [] },
        { hash: "2", short_hash: "2", subject: "b", author: "x", date: "", files: [] },
      ],
      staged_files: {
        committed: [{ path: "done.ts", status: "Modified" }],
        staged: [{ path: "a.ts", status: "Modified" }],
        unstaged: [{ path: "a.ts", status: "Modified" }, { path: "b.ts", status: "Modified" }],
        untracked: [{ path: "new.ts", status: "Added" }],
      },
    });
    expect(loss).toEqual({ commits: 2, uncommittedFiles: 3 });
  });

  it("reports nothing to lose for a clean branch", () => {
    expect(deletionLoss({ files: [], merge_base: "abc" })).toEqual({ commits: 0, uncommittedFiles: 0 });
  });
});
