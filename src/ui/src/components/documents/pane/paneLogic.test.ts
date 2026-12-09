import { describe, expect, it } from "vitest";
import type { DocumentChangedPayload } from "../../../types/documents";
import { CENTER_MIN_WIDTH, computePaneLayout, DOCUMENT_PANE_MIN_WIDTH } from "./paneLayout";
import { planVersionChange, shownVersion } from "./paneVersion";

describe("computePaneLayout", () => {
  const threshold = DOCUMENT_PANE_MIN_WIDTH + CENTER_MIN_WIDTH;

  it("sits beside the center at the chosen width when it fits", () => {
    expect(computePaneLayout(1200, 520)).toEqual({ mode: "side", width: 520, max: 720 });
  });

  it("keeps the center at its minimum by capping the pane", () => {
    expect(computePaneLayout(1000, 800)).toEqual({ mode: "side", width: 520, max: 520 });
  });

  it("never goes below the pane minimum", () => {
    expect(computePaneLayout(1200, 100)).toMatchObject({ width: DOCUMENT_PANE_MIN_WIDTH });
  });

  it("covers the center below the combined minimum, and not at it", () => {
    expect(computePaneLayout(threshold - 1, 520)).toEqual({ mode: "full" });
    expect(computePaneLayout(threshold, 520)).toEqual({
      mode: "side",
      width: DOCUMENT_PANE_MIN_WIDTH,
      max: DOCUMENT_PANE_MIN_WIDTH,
    });
  });

  it("stays beside the center before the first measurement", () => {
    expect(computePaneLayout(null, 520)).toEqual({ mode: "side", width: 520, max: Infinity });
  });
});

function event(patch: Partial<DocumentChangedPayload>): DocumentChangedPayload {
  return {
    document_id: "d1",
    version: 3,
    kind: "edited",
    chat_session_id: "s1",
    workspace_id: "w1",
    ...patch,
  };
}

describe("planVersionChange", () => {
  it("follows a new version from this session while showing the latest", () => {
    expect(planVersionChange({ paneVersion: null, latest: 2 }, event({}), "d1", "s1")).toEqual({
      paneVersion: null,
      latest: 3,
    });
    // An explicit number equal to the latest counts as showing the latest.
    expect(planVersionChange({ paneVersion: 2, latest: 2 }, event({}), "d1", "s1")).toEqual({
      paneVersion: null,
      latest: 3,
    });
  });

  it("stays on an older version and lets the newer one be offered", () => {
    const next = planVersionChange({ paneVersion: 1, latest: 2 }, event({}), "d1", "s1");
    expect(next).toEqual({ paneVersion: 1, latest: 3 });
    expect(shownVersion(next)).toBe(1);
  });

  it("pins the shown version for another session, the CLI or a restore", () => {
    for (const chat_session_id of ["s-other", null]) {
      expect(
        planVersionChange({ paneVersion: null, latest: 2 }, event({ chat_session_id }), "d1", "s1"),
      ).toEqual({ paneVersion: 2, latest: 3 });
    }
    expect(
      planVersionChange({ paneVersion: null, latest: 2 }, event({ kind: "restored" }), "d1", null),
    ).toEqual({ paneVersion: 2, latest: 3 });
  });

  it("ignores metadata changes, other documents and stale events", () => {
    const state = { paneVersion: null, latest: 2 };
    expect(planVersionChange(state, event({ kind: "meta", version: 2 }), "d1", "s1")).toBe(state);
    expect(planVersionChange(state, event({ document_id: "d2" }), "d1", "s1")).toBe(state);
    expect(planVersionChange(state, event({ version: 2 }), "d1", "s1")).toBe(state);
  });
});
