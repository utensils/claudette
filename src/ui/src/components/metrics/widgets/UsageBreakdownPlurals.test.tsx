// @vitest-environment happy-dom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import type { UsageBreakdownRow } from "../../../types/metrics";

const mocks = vi.hoisted(() => ({ getUsageBreakdown: vi.fn() }));

vi.mock("../../../services/tauri", () => ({
  getUsageBreakdown: mocks.getUsageBreakdown,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

import i18n from "../../../i18n";
import { UsageBreakdown } from "./UsageBreakdown";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

function row(turns: number, unpricedTurns: number): UsageBreakdownRow {
  return {
    harness: "claude_code",
    backendKind: null,
    model: "opus",
    turns,
    inputTokens: 1,
    outputTokens: 1,
    cacheReadTokens: 0,
    cacheCreationTokens: 0,
    subagentTokens: 0,
    cost: 1,
    estimatedCost: 0,
    estimatedTurns: 0,
    unpricedTurns,
  };
}

async function render(r: UsageBreakdownRow): Promise<string> {
  await i18n.changeLanguage("en");
  mocks.getUsageBreakdown.mockResolvedValue({ range: "7d", rows: [r] });
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(<UsageBreakdown />);
  });
  await act(async () => {
    await Promise.resolve();
  });
  const text = container.textContent ?? "";
  act(() => root.unmount());
  container.remove();
  return text;
}

describe("UsageBreakdown plurals (en)", () => {
  it("uses the singular for one turn", async () => {
    const text = await render(row(1, 1));
    expect(text).toContain("1 turn");
    expect(text).not.toContain("1 turns");
    expect(text).toContain("1 turn unpriced");
    expect(text).not.toContain("1 turns unpriced");
    expect(text).toContain("Claude Code");
  });

  it("uses the plural for two turns", async () => {
    const text = await render(row(3, 2));
    expect(text).toContain("3 turns");
    expect(text).toContain("2 turns unpriced");
  });
});
