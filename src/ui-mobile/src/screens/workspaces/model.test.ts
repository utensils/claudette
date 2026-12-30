import { describe, expect, it } from "vitest";
import { clip, baseBranch } from "./model";

const repos = [
  { id: "a", name: "a", path: "/a", base_branch: "develop" },
  { id: "b", name: "b", path: "/b" },
  { id: "c", name: "c", path: "/c", default_remote: "upstream" },
];

describe("baseBranch", () => {
  it("prefers the repository's own base branch", () => {
    expect(baseBranch(repos, { a: "origin/main" }, "a")).toBe("develop");
  });
  it("strips the remote from the host's resolved default", () => {
    expect(baseBranch(repos, { b: "origin/main", c: "upstream/trunk" }, "b")).toBe("main");
    expect(baseBranch(repos, { c: "upstream/trunk" }, "c")).toBe("trunk");
  });
  it("keeps a branch name that merely contains a slash", () => {
    expect(baseBranch(repos, { b: "release/1.0" }, "b")).toBe("release/1.0");
  });
  it("is null when the host says nothing", () => {
    expect(baseBranch(repos, undefined, "b")).toBeNull();
  });
});

describe("clip", () => {
  it("puts a long request on one line and marks the cut", () => {
    expect(clip("git push")).toBe("git push");
    const long = clip(`{\n  "sql": "${"x".repeat(300)}"\n}`);
    expect(long).toHaveLength(120);
    expect(long.endsWith("…")).toBe(true);
    expect(long).not.toContain("\n");
  });
});
