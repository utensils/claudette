import { describe, expect, it, vi } from "vitest";
import "../../i18n";
import {
  executeAddDirCommand,
  formatShortDirName,
  matchesAddDirMention,
  parseAddDirArgs,
  parseLeadingAddDir,
  splitShellPaths,
  type AddDirExecutorDeps,
} from "./addDirCommand";

describe("parseLeadingAddDir", () => {
  it("parses both /add-dir and @add-dir forms", () => {
    expect(parseLeadingAddDir("/add-dir /tmp/foo")).toEqual({
      prefix: "/",
      args: "/tmp/foo",
    });
    expect(parseLeadingAddDir("@add-dir ../sibling")).toEqual({
      prefix: "@",
      args: "../sibling",
    });
    expect(parseLeadingAddDir("  @ADD-DIR  ")).toEqual({
      prefix: "@",
      args: "",
    });
    expect(parseLeadingAddDir("/add-dir")).toEqual({
      prefix: "/",
      args: "",
    });
  });

  it("ignores unrelated commands and mentions", () => {
    expect(parseLeadingAddDir("/add-directory /tmp")).toBeNull();
    expect(parseLeadingAddDir("@src/main.rs")).toBeNull();
    expect(parseLeadingAddDir("hello @add-dir /tmp")).toBeNull();
  });
});

describe("splitShellPaths", () => {
  it("preserves quoted paths and escaped spaces", () => {
    expect(splitShellPaths('"/tmp/my folder" ../other')).toEqual([
      "/tmp/my folder",
      "../other",
    ]);
    expect(splitShellPaths("'/Users/me/dir with spaces'")).toEqual([
      "/Users/me/dir with spaces",
    ]);
    expect(splitShellPaths("/tmp/foo\\ bar /tmp/baz")).toEqual([
      "/tmp/foo bar",
      "/tmp/baz",
    ]);
  });
});

describe("parseAddDirArgs", () => {
  it("recognizes subcommands and path arguments", () => {
    expect(parseAddDirArgs("")).toEqual({ kind: "pick_or_list" });
    expect(parseAddDirArgs("list")).toEqual({ kind: "list" });
    expect(parseAddDirArgs("ls")).toEqual({ kind: "list" });
    expect(parseAddDirArgs("clear")).toEqual({ kind: "clear" });
    expect(parseAddDirArgs("remove /tmp/a")).toEqual({
      kind: "remove",
      paths: ["/tmp/a"],
    });
    expect(parseAddDirArgs("rm")).toEqual({ kind: "usage_error" });
    expect(parseAddDirArgs("/tmp/a /tmp/b")).toEqual({
      kind: "add",
      paths: ["/tmp/a", "/tmp/b"],
    });
  });
});

describe("matchesAddDirMention & formatShortDirName", () => {
  it("matches @add-dir mention queries cleanly", () => {
    expect(matchesAddDirMention("")).toBe(false);
    expect(matchesAddDirMention("add")).toBe(true);
    expect(matchesAddDirMention("add-dir")).toBe(true);
    expect(matchesAddDirMention("DIR")).toBe(true);
    expect(matchesAddDirMention("readme")).toBe(false);
  });

  it("shortens long directory paths to the last two segments", () => {
    expect(formatShortDirName("/Users/spork/Projects/other-repo")).toBe(
      "Projects/other-repo",
    );
    expect(formatShortDirName("/tmp/foo/")).toBe("/tmp/foo");
    expect(formatShortDirName("C:\\Users\\dev\\code\\lib")).toBe("code/lib");
  });
});

describe("executeAddDirCommand", () => {
  function makeDeps(
    overrides: Partial<AddDirExecutorDeps> = {},
  ): AddDirExecutorDeps {
    return {
      sessionId: "sess-1",
      listDirs: vi.fn(async () => []),
      addDir: vi.fn(async (_sid, path) => ({
        path,
        already_present: false,
        is_worktree_root: false,
        dirs: [path],
      })),
      removeDir: vi.fn(async (_sid, path) => ({
        removed: path,
        dirs: [],
      })),
      clearDirs: vi.fn(async () => 1),
      setSessionDirs: vi.fn(),
      addLocalMessage: vi.fn(),
      ...overrides,
    };
  }

  it("adds a directory and updates the session store", async () => {
    const deps = makeDeps();
    await executeAddDirCommand("/tmp/shared", deps);
    expect(deps.addDir).toHaveBeenCalledWith("sess-1", "/tmp/shared");
    expect(deps.setSessionDirs).toHaveBeenCalledWith("sess-1", ["/tmp/shared"]);
    expect(deps.addLocalMessage).toHaveBeenCalledWith(
      expect.stringContaining("/tmp/shared"),
    );
  });

  it("opens the picker on empty args when available, and adds selected dirs", async () => {
    const deps = makeDeps({
      pickDirectories: vi.fn(async () => ["/tmp/picked"]),
    });
    await executeAddDirCommand("", deps);
    expect(deps.pickDirectories).toHaveBeenCalledTimes(1);
    expect(deps.addDir).toHaveBeenCalledWith("sess-1", "/tmp/picked");
    expect(deps.setSessionDirs).toHaveBeenCalledWith("sess-1", ["/tmp/picked"]);
  });

  it("falls back to listing dirs when picker is cancelled or unavailable", async () => {
    const deps = makeDeps({
      listDirs: vi.fn(async () => ["/tmp/existing"]),
      pickDirectories: vi.fn(async () => null),
    });
    await executeAddDirCommand("", deps);
    expect(deps.listDirs).toHaveBeenCalledWith("sess-1");
    expect(deps.addLocalMessage).toHaveBeenCalledWith(
      expect.stringContaining("/tmp/existing"),
    );
  });

  it("removes and clears directories", async () => {
    const deps = makeDeps();
    await executeAddDirCommand("remove /tmp/old", deps);
    expect(deps.removeDir).toHaveBeenCalledWith("sess-1", "/tmp/old");
    expect(deps.setSessionDirs).toHaveBeenCalledWith("sess-1", []);

    await executeAddDirCommand("clear", deps);
    expect(deps.clearDirs).toHaveBeenCalledWith("sess-1");
  });
});
