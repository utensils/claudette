import { describe, expect, it } from "vitest";
import { docCardModel } from "./docCardModel";
import { isDocCardActivity, normalizeDocToolCall } from "./docToolCall";
import { RECORDED, RECORDED_HTML, recordedActivities, type Harness } from "./docToolShapes.test-util";

// Real tool calls recorded from a live dev app (Claude Code and Antigravity;
// Codex is still derived, see docToolShapes.test-util.ts).

type RecordedHarness = Extract<Harness, "claude_code" | "antigravity">;
const RECORDED_HARNESSES: RecordedHarness[] = ["claude_code", "antigravity"];

const IDS: Record<RecordedHarness, string> = {
  claude_code: "1145a5a7-8cca-4ffb-b084-ff2425cdbad0",
  antigravity: "9eb932b3-5133-4b4f-bce6-7289d23197a9",
};
const TITLES: Record<RecordedHarness, string> = {
  claude_code: "UAT Claude Code",
  antigravity: "UAT Antigravity",
};

function activityFor(harness: Harness, label: string) {
  const found = recordedActivities().find((r) => r.call.harness === harness && r.call.label === label);
  if (!found) throw new Error(`no recording for ${harness} ${label}`);
  return found.activity;
}

describe("recorded document tool calls", () => {
  it("covers four calls for each recorded harness", () => {
    for (const harness of RECORDED_HARNESSES) {
      expect(RECORDED.filter((r) => r.harness === harness).map((r) => r.label)).toEqual([
        "doc_guide",
        "doc_create ok",
        "doc_edit ok",
        "doc_edit conflict",
      ]);
    }
  });

  for (const harness of RECORDED_HARNESSES) {
    describe(harness, () => {
      const id = IDS[harness];
      const title = TITLES[harness];

      it("builds the published card from doc_create", () => {
        expect(docCardModel(activityFor(harness, "doc_create ok"), false)).toMatchObject({
          kind: "published",
          documentId: id,
          version: 1,
          title,
          byteSize: RECORDED_HTML.length,
          warnings: [],
          notes: [],
        });
      });

      it("builds the revision card from a successful doc_edit", () => {
        expect(docCardModel(activityFor(harness, "doc_edit ok"), false)).toMatchObject({
          kind: "revision",
          documentId: id,
          fromVersion: 1,
          version: 2,
          title,
          added: 1,
          removed: 1,
        });
      });

      it("builds the conflict card from a stale doc_edit", () => {
        expect(docCardModel(activityFor(harness, "doc_edit conflict"), false)).toEqual({
          kind: "conflict",
          documentId: id,
          staleVersion: 1,
          currentVersion: 2,
        });
      });

      it("gates cards on isDocCardActivity: false for doc_guide, true for the card tools", () => {
        // ToolActivityRow checks this before docCardModel, so it is the real
        // reason a doc_guide call renders as the ordinary row.
        expect(isDocCardActivity(activityFor(harness, "doc_guide"))).toBe(false);
        for (const label of ["doc_create ok", "doc_edit ok", "doc_edit conflict"]) {
          expect(isDocCardActivity(activityFor(harness, label))).toBe(true);
        }
      });

      it("pins docCardModel for the truncated doc_guide result", () => {
        // docCardModel does not filter by tool. It is null here only because
        // the recorded (truncated) result is not parseable, not because
        // doc_guide is not a card tool.
        const activity = activityFor(harness, "doc_guide");
        expect(docCardModel(activity, false)).toBeNull();
        expect(docCardModel(activity, true)).toBeNull();
      });
    });
  }

  it("Claude Code stores a success as a content-block array but a conflict as the bare object", () => {
    const ok = activityFor("claude_code", "doc_edit ok");
    const conflict = activityFor("claude_code", "doc_edit conflict");
    expect(Array.isArray(JSON.parse(ok.resultText))).toBe(true);
    const bare: unknown = JSON.parse(conflict.resultText);
    expect(Array.isArray(bare)).toBe(false);
    expect(bare).toMatchObject({ error: "version_conflict" });
    expect(normalizeDocToolCall(conflict)?.result).toMatchObject({
      state: "error",
      code: "version_conflict",
    });
  });

  it("Antigravity adds toolSummary to the input and stores bare result strings", () => {
    for (const label of ["doc_guide", "doc_create ok", "doc_edit ok", "doc_edit conflict"]) {
      const activity = activityFor("antigravity", label);
      const input = JSON.parse(activity.inputJson) as Record<string, unknown>;
      expect(typeof input.toolSummary).toBe("string");
    }
    for (const label of ["doc_create ok", "doc_edit ok", "doc_edit conflict"]) {
      const text = activityFor("antigravity", label).resultText;
      expect(text.startsWith("{")).toBe(true);
    }
  });

  it("Antigravity replaces a long doc_guide result with a truncation notice", () => {
    const activity = activityFor("antigravity", "doc_guide");
    expect(activity.resultText).toContain("The tool's output was truncated");
    expect(docCardModel(activity, false)).toBeNull();
  });
});
