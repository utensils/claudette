import { describe, expect, it } from "vitest";
import type { ClaudeModelAccess } from "../../services/tauri/claudeAccounts";
import { subagentModelLabel } from "../../utils/subagentModel";
import { MODELS } from "./modelRegistry";
import { accessBadgeGroups, modelAccessBadge, shortAccessBadge } from "./modelAccess";

const CVP = "CVP: Defense Access";
const access = (ids: string[]): ClaudeModelAccess => ({
  badges: Object.fromEntries(ids.map((id) => [id, CVP])),
  checked_at_ms: 1,
  error: null,
});

describe("modelAccessBadge", () => {
  it("finds the badge for a nickname, a 1M variant and a dated id", () => {
    const known = access(["claude-opus-5-6", "claude-opus-4-8", "claude-opus-4-5-20251101"]);
    expect(modelAccessBadge("opus", known)).toBe(CVP);
    expect(modelAccessBadge("claude-opus-4-8[1m]", known)).toBe(CVP);
    expect(modelAccessBadge("claude-opus-4-5", known)).toBe(CVP);
  });

  it("does not spread a badge to other models", () => {
    const known = access(["claude-opus-5-6"]);
    expect(modelAccessBadge("claude-opus-5", known)).toBeNull();
    expect(modelAccessBadge("claude-opus-5-5", known)).toBeNull();
    expect(modelAccessBadge("claude-fable-5-2", known)).toBeNull();
    expect(modelAccessBadge("opus", undefined)).toBeNull();
  });

  it("resolves each nickname to the version its picker row names", () => {
    for (const nickname of ["opus", "sonnet", "haiku"]) {
      const label = MODELS.find((m) => m.id === nickname)!.label;
      const id = `claude-${label.toLowerCase().replace(/[ .]/g, "-")}`;
      expect(subagentModelLabel(id)).toBe(label);
      expect(modelAccessBadge(nickname, access([id])), nickname).toBe(CVP);
    }
  });
});

describe("badge text", () => {
  it("shortens to the program name", () => {
    expect(shortAccessBadge(CVP)).toBe("CVP");
    expect(shortAccessBadge("Early access")).toBe("Early access");
  });

  it("groups models by badge", () => {
    const mixed = access(["claude-opus-5-6", "claude-mythos-5-2"]);
    mixed.badges["claude-sonnet-5-6"] = "Other";
    expect(accessBadgeGroups(mixed)).toEqual([
      { badge: CVP, models: ["Opus 5.6", "Mythos 5.2"] },
      { badge: "Other", models: ["Sonnet 5.6"] },
    ]);
  });
});
