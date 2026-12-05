import { describe, expect, it } from "vitest";
import i18n from "../../i18n";
import { formatWorkspaceTotals } from "./workspaceUsageTotals";

const t = i18n.getFixedT("en", "chat");

describe("formatWorkspaceTotals", () => {
  it("joins chats, tokens and cost with middle dots", () => {
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 3, totalTokens: 2_840_000, costUsd: 7.9 },
        t,
      ),
    ).toBe("3 chats · 2.8M tok · $7.90");
  });

  it("uses the singular for one chat", () => {
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 1, totalTokens: 1200, costUsd: 0.5 },
        t,
      ),
    ).toBe("1 chat · 1.2k tok · $0.50");
  });

  it("drops zero token and cost segments", () => {
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 2, totalTokens: 0, costUsd: 0 },
        t,
      ),
    ).toBe("2 chats");
  });

  it("hides the line when totals are unavailable or empty", () => {
    expect(formatWorkspaceTotals(null, t)).toBeNull();
    expect(formatWorkspaceTotals(undefined, t)).toBeNull();
    expect(
      formatWorkspaceTotals(
        { workspaceId: "w", chatCount: 0, totalTokens: 0, costUsd: 0 },
        t,
      ),
    ).toBeNull();
  });
});
