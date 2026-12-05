// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../stores/useAppStore";
import type { FileEntry } from "../../services/tauri";
import { FileTree } from "./FileTree";
import { filterFileEntries } from "./fileTreeFilter";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const WS = "file-tree-filter-ws";

const entries: FileEntry[] = [
  { path: "README.md", is_directory: false },
  { path: "src/ui/Button.tsx", is_directory: false },
  { path: "src/lib/util.rs", is_directory: false },
];

let root: Root | null = null;
let container: HTMLElement | null = null;

function render(query: string) {
  const filtered = filterFileEntries(entries, query);
  return (
    <FileTree
      workspaceId={WS}
      entries={filtered ? filtered.entries : entries}
      expandedOverride={filtered ? filtered.expanded : null}
      activeFilePath={null}
      onActivateFile={() => {}}
      onActivateDiff={() => {}}
      onContextMenu={() => {}}
      creatingParentPath={null}
      onCreateCommit={() => Promise.resolve(true)}
      onCreateCancel={() => {}}
      focusRequest={0}
      renamingPath={null}
      onRenameCommit={() => Promise.resolve(true)}
      onRenameCancel={() => {}}
    />
  );
}

function rowNames(): string[] {
  return Array.from(container!.querySelectorAll('[role="treeitem"]')).map(
    (el) => el.textContent?.trim() ?? "",
  );
}

beforeEach(() => {
  // The user had only `src/` open before filtering.
  useAppStore.setState({
    allFilesExpandedDirsByWorkspace: { [WS]: { "src/": true } },
    allFilesSelectedPathByWorkspace: {},
  });
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root?.unmount());
  container?.remove();
});

describe("FileTree with the Files filter", () => {
  it("shows matches with their folders expanded, then restores the stored expansion", async () => {
    await act(async () => root!.render(render("")));
    const before = rowNames();
    expect(before.some((n) => n.includes("Button.tsx"))).toBe(false);

    await act(async () => root!.render(render("button")));
    const filtered = rowNames();
    expect(filtered.some((n) => n.includes("Button.tsx"))).toBe(true);
    expect(filtered.some((n) => n.includes("README.md"))).toBe(false);
    expect(filtered.some((n) => n.includes("util.rs"))).toBe(false);
    // Filtering never writes the stored expansion.
    expect(useAppStore.getState().allFilesExpandedDirsByWorkspace[WS]).toEqual({ "src/": true });

    await act(async () => root!.render(render("")));
    expect(rowNames()).toEqual(before);
  });
});
