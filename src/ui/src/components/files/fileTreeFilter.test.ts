import { describe, expect, it } from "vitest";
import type { FileEntry } from "../../services/tauri";
import { buildFileTree, flattenVisible } from "../../utils/buildFileTree";
import { filterFileEntries } from "./fileTreeFilter";

const file = (path: string): FileEntry => ({ path, is_directory: false });

const entries = [
  file("README.md"),
  file("src/ui/Button.tsx"),
  file("src/ui/Menu.tsx"),
  file("src/lib/button_utils.rs"),
  file("docs/guide.md"),
];

describe("filterFileEntries", () => {
  it("does not filter for an empty or blank query", () => {
    expect(filterFileEntries(entries, "")).toBeNull();
    expect(filterFileEntries(entries, "   ")).toBeNull();
  });

  it("matches names and paths case-insensitively", () => {
    expect(filterFileEntries(entries, "BUTTON")!.entries.map((e) => e.path)).toEqual([
      "src/ui/Button.tsx",
      "src/lib/button_utils.rs",
    ]);
    expect(filterFileEntries(entries, "src/ui/")!.entries.map((e) => e.path)).toEqual([
      "src/ui/Button.tsx",
      "src/ui/Menu.tsx",
    ]);
  });

  it("expands every ancestor folder of a match", () => {
    const result = filterFileEntries(entries, "button")!;
    expect(result.expanded).toEqual({ "src/": true, "src/ui/": true, "src/lib/": true });
    // The tree built from the filtered entries shows every match.
    const visible = flattenVisible(buildFileTree(result.entries), result.expanded);
    expect(visible.map((v) => v.node.path)).toEqual([
      "src/",
      "src/lib/",
      "src/lib/button_utils.rs",
      "src/ui/",
      "src/ui/Button.tsx",
    ]);
  });

  it("returns no entries when nothing matches", () => {
    expect(filterFileEntries(entries, "zzz")).toEqual({ entries: [], expanded: {} });
  });
});
