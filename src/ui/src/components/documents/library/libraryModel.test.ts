import { describe, expect, it } from "vitest";
import {
  gridColumns,
  harnessLabel,
  hasActiveFilters,
  nextItemIndex,
  provenanceLabel,
  snippetSegments,
  workspaceChoices,
} from "./libraryModel";
import { DEFAULT_DOCUMENTS_FILTERS } from "../../../stores/slices/documentsSlice";
import type { DocumentFacets } from "../../../types/documents";

describe("snippetSegments", () => {
  it("splits plain and matched runs", () => {
    expect(snippetSegments("p95 latency rose", [{ start: 4, end: 11 }])).toEqual([
      { text: "p95 ", match: false },
      { text: "latency", match: true },
      { text: " rose", match: false },
    ]);
  });

  it("handles a range at each edge", () => {
    expect(snippetSegments("flake", [{ start: 0, end: 5 }])).toEqual([
      { text: "flake", match: true },
    ]);
    expect(
      snippetSegments("flake report", [
        { start: 0, end: 5 },
        { start: 6, end: 12 },
      ]),
    ).toEqual([
      { text: "flake", match: true },
      { text: " ", match: false },
      { text: "report", match: true },
    ]);
  });

  it("uses UTF-16 offsets, so text after non-ASCII characters lines up", () => {
    // "café " is 5 units, the emoji 2, the space 1: "flake" is at 8..13.
    const text = "café 😀 flake report";
    expect(snippetSegments(text, [{ start: 8, end: 13 }])).toEqual([
      { text: "café 😀 ", match: false },
      { text: "flake", match: true },
      { text: " report", match: false },
    ]);
  });

  it("never treats the text as markup", () => {
    const text = '<img src=x onerror="alert(1)"> flake <script>x</script>';
    const start = text.indexOf("flake");
    const segments = snippetSegments(text, [{ start, end: start + 5 }]);
    expect(segments.map((s) => s.text).join("")).toBe(text);
    expect(segments.find((s) => s.match)?.text).toBe("flake");
  });

  it("clamps, orders and de-overlaps untrusted ranges", () => {
    const joined = (text: string, ranges: { start: number; end: number }[]) =>
      snippetSegments(text, ranges).map((s) => s.text).join("");
    expect(joined("abcdef", [{ start: -5, end: 99 }])).toBe("abcdef");
    expect(snippetSegments("abcdef", [{ start: 4, end: 2 }])).toEqual([
      { text: "abcdef", match: false },
    ]);
    expect(
      snippetSegments("abcdef", [
        { start: 3, end: 5 },
        { start: 1, end: 4 },
      ]),
    ).toEqual([
      { text: "a", match: false },
      { text: "bcde", match: true },
      { text: "f", match: false },
    ]);
    expect(snippetSegments("", [{ start: 0, end: 3 }])).toEqual([]);
    expect(snippetSegments("abc", [{ start: Number.NaN, end: 2 }])).toEqual([
      { text: "abc", match: false },
    ]);
  });
});

describe("labels", () => {
  it("joins the recorded names, with whatever exists", () => {
    const base = {
      harness: null,
      repository_id: null,
      repository_name: null,
      workspace_id: null,
      workspace_name: null,
      chat_session_id: null,
      chat_message_id: null,
    };
    expect(
      provenanceLabel({ ...base, repository_name: "seed-shop", workspace_name: "checkout" }),
    ).toBe("seed-shop / checkout");
    expect(provenanceLabel({ ...base, repository_name: "seed-shop" })).toBe("seed-shop");
    expect(provenanceLabel(base)).toBe("");
  });

  it("names known harnesses and shows others as stored", () => {
    expect(harnessLabel("claude_code")).toBe("Claude Code");
    expect(harnessLabel("CLI")).toBe("CLI");
    expect(harnessLabel("some_new_harness")).toBe("some_new_harness");
  });
});

describe("choices and filters", () => {
  const facets: DocumentFacets = {
    repositories: [],
    workspaces: [
      { id: "w1", name: "a", repository_id: "r1" },
      { id: "w2", name: "b", repository_id: "r2" },
      { id: "w3", name: "c", repository_id: null },
    ],
    harnesses: [],
    tags: [],
    pinned_count: 0,
  };

  it("offers a repository's workspaces, and unknown ones, once a repository is chosen", () => {
    expect(workspaceChoices(facets, null).map((w) => w.id)).toEqual(["w1", "w2", "w3"]);
    expect(workspaceChoices(facets, "r1").map((w) => w.id)).toEqual(["w1", "w3"]);
  });

  it("knows when any filter or query is set", () => {
    expect(hasActiveFilters(DEFAULT_DOCUMENTS_FILTERS)).toBe(false);
    expect(hasActiveFilters({ ...DEFAULT_DOCUMENTS_FILTERS, query: "  " })).toBe(false);
    for (const patch of [
      { query: "x" },
      { repositoryId: "r" },
      { workspaceId: "w" },
      { harness: "codex" },
      { tag: "ci" },
      { updated: "week" as const },
      { archived: true },
      { pinned: true },
    ]) {
      expect(hasActiveFilters({ ...DEFAULT_DOCUMENTS_FILTERS, ...patch })).toBe(true);
    }
  });
});

describe("keyboard movement", () => {
  it("moves by one across and by a row down in a grid", () => {
    expect(nextItemIndex("ArrowRight", 0, 10, 3)).toBe(1);
    expect(nextItemIndex("ArrowLeft", 0, 10, 3)).toBe(0);
    expect(nextItemIndex("ArrowDown", 1, 10, 3)).toBe(4);
    expect(nextItemIndex("ArrowDown", 8, 10, 3)).toBe(9);
    expect(nextItemIndex("ArrowUp", 4, 10, 3)).toBe(1);
    expect(nextItemIndex("ArrowUp", 1, 10, 3)).toBe(0);
    expect(nextItemIndex("Home", 5, 10, 3)).toBe(0);
    expect(nextItemIndex("End", 5, 10, 3)).toBe(9);
  });

  it("moves by one up and down in a list and ignores left and right", () => {
    expect(nextItemIndex("ArrowDown", 2, 5, 1)).toBe(3);
    expect(nextItemIndex("ArrowUp", 2, 5, 1)).toBe(1);
    expect(nextItemIndex("ArrowRight", 2, 5, 1)).toBeNull();
    expect(nextItemIndex("ArrowLeft", 2, 5, 1)).toBeNull();
  });

  it("ignores other keys and empty lists", () => {
    expect(nextItemIndex("a", 0, 5, 1)).toBeNull();
    expect(nextItemIndex("ArrowDown", 0, 0, 1)).toBeNull();
  });

  it("fits cards to the width, at least one column", () => {
    expect(gridColumns(0, 260, 16)).toBe(1);
    expect(gridColumns(100, 260, 16)).toBe(1);
    expect(gridColumns(820, 260, 16)).toBe(3);
  });
});
