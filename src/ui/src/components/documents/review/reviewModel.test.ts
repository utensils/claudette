import { describe, expect, it } from "vitest";
import type { DiffRow, DocumentVersion } from "../../../types/documents";
import {
  MAX_LINE_CHARS,
  addTag,
  clipLine,
  gapBetween,
  resolveSelection,
  restoreTarget,
  toggleCompare,
} from "./reviewModel";

const versions = [3, 2, 1].map((number) => ({ number }) as DocumentVersion);

describe("resolveSelection", () => {
  it("follows the current version for null", () => {
    expect(resolveSelection({ version: null, compareTo: null }, 3, versions)).toEqual({ to: 3, from: null });
  });
  it("orders a comparison older to newer", () => {
    expect(resolveSelection({ version: 1, compareTo: 3 }, 3, versions)).toEqual({ to: 3, from: 1 });
    expect(resolveSelection({ version: 3, compareTo: 1 }, 3, versions)).toEqual({ to: 3, from: 1 });
  });
  it("drops what does not exist or compares a version with itself", () => {
    expect(resolveSelection({ version: 9, compareTo: 8 }, 3, versions)).toEqual({ to: 3, from: null });
    expect(resolveSelection({ version: 2, compareTo: 2 }, 3, versions)).toEqual({ to: 2, from: null });
  });
});

describe("toggleCompare", () => {
  it("starts, swaps out and ends a comparison", () => {
    expect(toggleCompare({ to: 3, from: null }, 1)).toEqual({ version: 3, compareTo: 1 });
    expect(toggleCompare({ to: 3, from: null }, 3)).toEqual({ version: 3, compareTo: null });
    expect(toggleCompare({ to: 3, from: 1 }, 1)).toEqual({ version: 3, compareTo: null });
    expect(toggleCompare({ to: 3, from: 1 }, 3)).toEqual({ version: 1, compareTo: null });
    expect(toggleCompare({ to: 3, from: 1 }, 2)).toEqual({ version: 3, compareTo: 2 });
  });
});

describe("restoreTarget", () => {
  it("is the newer side, and nothing for the current version", () => {
    expect(restoreTarget({ to: 2, from: null }, 3)).toBe(2);
    expect(restoreTarget({ to: 2, from: 1 }, 3)).toBe(2);
    expect(restoreTarget({ to: 3, from: 1 }, 3)).toBeNull();
  });
});

describe("clipLine", () => {
  it("leaves short lines and cuts long ones without splitting a surrogate pair", () => {
    expect(clipLine("abc")).toEqual({ shown: "abc", omitted: 0 });
    const long = "a".repeat(MAX_LINE_CHARS - 1) + "😀" + "b".repeat(10);
    const { shown, omitted } = clipLine(long);
    expect(shown).toBe("a".repeat(MAX_LINE_CHARS - 1));
    expect(omitted).toBe(long.length - shown.length);
  });
});

describe("gapBetween", () => {
  const eq = (n: number): DiffRow => ({ op: "eq", old_line: n, new_line: n, text: "" });
  const del = (n: number): DiffRow => ({ op: "del", old_line: n, new_line: null, text: "" });
  it("counts the lines between hunks by new-side numbers, skipping deletions", () => {
    expect(gapBetween([eq(1), del(2)], [eq(12)])).toBe(10);
    expect(gapBetween([eq(5)], [eq(6)])).toBe(0);
  });
  it("is zero when the borders cannot be told", () => {
    expect(gapBetween([del(1)], [eq(5)])).toBe(0);
  });
});

describe("addTag", () => {
  it("trims, dedupes case-insensitively and limits like the core", () => {
    expect(addTag(["perf"], "  ci ")).toEqual({ ok: true, tags: ["perf", "ci"] });
    expect(addTag(["perf"], "PERF")).toMatchObject({ ok: false, reason: "exists" });
    expect(addTag([], "   ")).toMatchObject({ ok: false, reason: "empty" });
    expect(addTag([], "x".repeat(40))).toMatchObject({ ok: true });
    expect(addTag([], "x".repeat(41))).toMatchObject({ ok: false, reason: "too_long" });
  });
});
