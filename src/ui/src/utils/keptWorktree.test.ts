import { describe, expect, it } from "vitest";
import i18n from "../i18n";
import { type LeftWorktree, worktreeLeft, worktreeLeftMessage } from "./keptWorktree";

const left: LeftWorktree = { path: "/wt/a", why: "uncommitted_files", detail: null, restorable: true };

describe("worktreeLeft", () => {
  it("reads what a host reports, and nothing from one that doesn't", () => {
    expect(worktreeLeft({ worktree_left: left })).toEqual(left);
    expect(worktreeLeft({ worktree_left: null })).toBeNull();
    expect(worktreeLeft({})).toBeNull();
    expect(worktreeLeft(null)).toBeNull();
  });

  it("still reads a host that only reports the path", () => {
    expect(worktreeLeft({ kept_worktree_path: "/wt/a" })).toEqual(left);
    expect(worktreeLeft({ kept_worktree_path: null })).toBeNull();
  });
});

describe("worktreeLeftMessage", () => {
  const languages = ["en", "de", "es", "fr", "ja", "pt-BR", "zh-CN"];

  it.each(languages)("says in %s that ignored files were deleted, where they were", (lng) => {
    const t = i18n.getFixedT(lng, "sidebar");
    for (const why of ["uncommitted_files", "unsaved_commits", "nested_worktree"]) {
      const text = worktreeLeftMessage(t, "feature", { ...left, why, detail: "/wt/a/inner" });
      expect(text).toContain("/wt/a");
      expect(text).toContain(".env");
      expect(text).toContain(t("archive_kept_reopen"));
    }
    for (const why of ["not_removed", "leftover", "something_newer"]) {
      const text = worktreeLeftMessage(t, "feature", { ...left, why, detail: "it is locked" });
      expect(text).toContain("it is locked");
      expect(text).not.toContain(".env");
    }
  });

  it("does not promise a restore that needs the branch checked out first", () => {
    const text = worktreeLeftMessage(i18n.getFixedT("en", "sidebar"), "feature", { ...left, restorable: false });
    expect(text).toContain("Check out the workspace's branch");
    expect(text).not.toContain("to reopen it");
  });

  it.each(languages)("tells a directory git doesn't list from a leftover in %s", (lng) => {
    const t = i18n.getFixedT(lng, "sidebar");
    const text = worktreeLeftMessage(t, "feature", { ...left, why: "not_a_worktree", restorable: false });
    expect(text).toBe(t("archive_kept_unlisted", { name: "feature", path: "/wt/a" }));
    expect(text).toContain("/wt/a");
    expect(text).not.toContain(".env");
  });

  it("offers no restore for the rest of a partial removal", () => {
    const text = worktreeLeftMessage(i18n.getFixedT("en", "sidebar"), "feature", { ...left, why: "leftover", restorable: false });
    expect(text).toContain("can't be restored");
    expect(text).not.toContain("Check out");
  });
});
