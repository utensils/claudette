import { describe, expect, it } from "vitest";
import { resolvePrTag } from "./prTagModel";
import type { ScmSummary } from "../../types/plugin";

const summary = (over: Partial<ScmSummary>): ScmSummary => ({
  hasPr: true,
  prState: "open",
  ciState: null,
  lastUpdated: 0,
  ...over,
});

describe("resolvePrTag", () => {
  it("returns null without a PR, so the row shows no tag", () => {
    expect(resolvePrTag(undefined)).toBeNull();
    expect(resolvePrTag(summary({ hasPr: false, prState: null }))).toBeNull();
    expect(resolvePrTag(summary({ hasPr: true, prState: null }))).toBeNull();
  });

  it("carries the PR state in the glyph's shape", () => {
    expect(resolvePrTag(summary({ prState: "open" }))?.glyph).toBe("pull-request");
    expect(resolvePrTag(summary({ prState: "draft" }))?.glyph).toBe("pr-draft");
    expect(resolvePrTag(summary({ prState: "merged" }))?.glyph).toBe("merge");
    expect(resolvePrTag(summary({ prState: "closed" }))?.glyph).toBe("pr-closed");
  });

  it("turns red only for a failing check on a PR still in review", () => {
    const failing = (prState: ScmSummary["prState"], ciState: ScmSummary["ciState"]) =>
      resolvePrTag(summary({ prState, ciState }))?.failing;
    expect(failing("open", "failure")).toBe(true);
    expect(failing("draft", "failure")).toBe(true);
    expect(failing("open", "pending")).toBe(false);
    expect(failing("open", "success")).toBe(false);
    expect(failing("open", null)).toBe(false);
    expect(failing("merged", "failure")).toBe(false);
    expect(failing("closed", "failure")).toBe(false);
  });

  it("names the PR and CI state in the tooltip", () => {
    expect(resolvePrTag(summary({ prState: "open", ciState: "pending" }))?.title).toBe(
      "PR: open, CI: pending",
    );
    expect(resolvePrTag(summary({ prState: "merged" }))?.title).toBe("PR: merged");
  });

  it("falls back to the open glyph and the raw state outside the union", () => {
    const spec = resolvePrTag(
      summary({
        prState: "queued" as ScmSummary["prState"],
        ciState: "neutral" as ScmSummary["ciState"],
      }),
    );
    expect(spec?.glyph).toBe("pull-request");
    expect(spec?.title).toBe("PR: queued, CI: neutral");
  });
});
