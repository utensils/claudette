import { describe, expect, it } from "vitest";
import type { WorkspaceScmLink } from "../../types/plugin";
import { sessionPermissionLevel } from "./sessionPermissionLevel";

const link = (purpose?: "work" | "review"): WorkspaceScmLink => ({
  workspace_id: "w",
  repo_id: "r",
  kind: "pr",
  number: 7,
  url: "u",
  title: "t",
  created_at: "2026-12-22",
  ...(purpose ? { purpose } : {}),
});

describe("sessionPermissionLevel", () => {
  it("is review for every session of a review workspace", () => {
    const state = {
      permissionLevel: { s1: "full" as const },
      workspaceScmLinks: { w: link("review") },
    };
    expect(sessionPermissionLevel(state, "w", "s1")).toBe("review");
    expect(sessionPermissionLevel(state, "w", "new-tab")).toBe("review");
  });

  it("is the picked level, or full, anywhere else", () => {
    const cases: Record<string, WorkspaceScmLink>[] = [
      {},
      { w: link("work") },
      { w: link() },
    ];
    for (const links of cases) {
      const state = {
        permissionLevel: { s1: "standard" as const },
        workspaceScmLinks: links,
      };
      expect(sessionPermissionLevel(state, "w", "s1")).toBe("standard");
      expect(sessionPermissionLevel(state, "w", "s2")).toBe("full");
    }
  });
});
