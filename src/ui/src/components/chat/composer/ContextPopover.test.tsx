// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// useAppStore is called once per selector — match what each selector
// extracts so the new resolveSessionHarness path has real arrays / maps
// to inspect. Previously the mock returned a single token-stats object
// regardless of selector, which broke once the popover started reading
// `agentBackends.find(...)` from the store.
const fakeStoreState = {
  latestTurnUsage: {} as Record<string, unknown>,
  agentBackends: [] as Array<{ id: string; kind: string }>,
  selectedModelProvider: {} as Record<string, string>,
  defaultAgentBackendId: "anthropic",
};

vi.mock("../../../stores/useAppStore", () => ({
  useAppStore: vi.fn((selector: (s: typeof fakeStoreState) => unknown) =>
    typeof selector === "function" ? selector(fakeStoreState) : fakeStoreState,
  ),
}));

vi.mock("../contextMeterLogic", () => ({
  computeMeterState: vi.fn(() => ({
    totalTokens: 5000,
    capacity: 200000,
    fillPercent: 2.5,
    percentRounded: 3,
  })),
}));

vi.mock("../useSelectedModelEntry", () => ({
  useSelectedModelEntry: vi.fn(() => ({ contextWindowTokens: 200000 })),
}));

vi.mock("./segmentedMeterLogic", () => ({
  segmentedBand: vi.fn(() => "normal"),
  segmentedColor: vi.fn(() => "green"),
  stateLabel: vi.fn(() => "Normal"),
}));

const getSessionCostMock = vi.hoisted(() =>
  vi.fn<(chatSessionId: string) => Promise<SessionCostSummary>>(() =>
    Promise.resolve({
      costUsd: 0.42,
      hasEstimated: false,
      unpricedTurns: 0,
      inputTokens: 1000,
      outputTokens: 200,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
    }),
  ),
);

vi.mock("../../../services/tauri/metrics", () => ({
  getSessionCost: getSessionCostMock,
}));

vi.mock("./formatCost", () => ({
  formatCost: vi.fn((usd: number) => `$${usd.toFixed(2)}`),
}));

vi.mock("../formatTokens", () => ({
  formatTokens: vi.fn((n: number) => String(n)),
}));

import type { RefObject } from "react";
import type { SessionCostSummary } from "../../../types/metrics";
import { ContextPopover } from "./ContextPopover";

function fireMousedown(target: EventTarget) {
  target.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, composed: true }));
}

describe("ContextPopover", () => {
  let container: HTMLElement;
  let root: Root;

  beforeEach(() => {
    getSessionCostMock.mockReset();
    getSessionCostMock.mockResolvedValue({
      costUsd: 0.42,
      hasEstimated: false,
      unpricedTurns: 0,
      inputTokens: 1000,
      outputTokens: 200,
      cacheReadTokens: 0,
      cacheCreationTokens: 0,
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => { root.unmount(); });
    container.remove();
  });

  describe("click-outside handling with triggerRef", () => {
    it("does not call onClose when mousedown originates from the trigger element", async () => {
      const onClose = vi.fn();
      const triggerEl = document.createElement("button");
      document.body.appendChild(triggerEl);
      const triggerRef = { current: triggerEl } as RefObject<HTMLElement | null>;

      await act(async () => {
        root.render(
          <ContextPopover
            sessionId="s1"
            onClose={onClose}
            onCompact={vi.fn()}
            onClear={vi.fn()}
            triggerRef={triggerRef}
          />,
        );
      });

      fireMousedown(triggerEl);
      expect(onClose).not.toHaveBeenCalled();

      triggerEl.remove();
    });

    it("calls onClose when mousedown originates outside the popover and trigger", async () => {
      const onClose = vi.fn();
      const triggerEl = document.createElement("button");
      const outsideEl = document.createElement("div");
      document.body.appendChild(triggerEl);
      document.body.appendChild(outsideEl);
      const triggerRef = { current: triggerEl } as RefObject<HTMLElement | null>;

      await act(async () => {
        root.render(
          <ContextPopover
            sessionId="s1"
            onClose={onClose}
            onCompact={vi.fn()}
            onClear={vi.fn()}
            triggerRef={triggerRef}
          />,
        );
      });

      fireMousedown(outsideEl);
      expect(onClose).toHaveBeenCalledOnce();

      triggerEl.remove();
      outsideEl.remove();
    });

    it("does not call onClose when mousedown originates inside the popover", async () => {
      const onClose = vi.fn();

      await act(async () => {
        root.render(
          <ContextPopover
            sessionId="s1"
            onClose={onClose}
            onCompact={vi.fn()}
            onClear={vi.fn()}
          />,
        );
      });

      fireMousedown(container.firstElementChild!);
      expect(onClose).not.toHaveBeenCalled();
    });
  });

  describe("session cost readout", () => {
    it("displays reported session cost from getSessionCost", async () => {
      getSessionCostMock.mockResolvedValueOnce({
        costUsd: 1.85,
        hasEstimated: false,
        unpricedTurns: 0,
        inputTokens: 10_000,
        outputTokens: 2_000,
        cacheReadTokens: 50_000,
        cacheCreationTokens: 0,
      });

      await act(async () => {
        root.render(
          <ContextPopover
            sessionId="s-reported"
            onClose={vi.fn()}
            onCompact={vi.fn()}
            onClear={vi.fn()}
          />,
        );
      });

      expect(getSessionCostMock).toHaveBeenCalledWith("s-reported");
      const el = container.querySelector('[data-testid="context-session-cost"]');
      expect(el?.textContent).toBe("$1.85");
    });

    it("prefixes estimated session cost with ~", async () => {
      getSessionCostMock.mockResolvedValueOnce({
        costUsd: 0.75,
        hasEstimated: true,
        unpricedTurns: 0,
        inputTokens: 10_000,
        outputTokens: 2_000,
        cacheReadTokens: 100_000,
        cacheCreationTokens: 0,
      });

      await act(async () => {
        root.render(
          <ContextPopover
            sessionId="s-est"
            onClose={vi.fn()}
            onCompact={vi.fn()}
            onClear={vi.fn()}
          />,
        );
      });

      const el = container.querySelector('[data-testid="context-session-cost"]');
      expect(el?.textContent).toBe("~$0.75");
    });

    it("displays an em dash when the session has no priced turns (e.g. local/Ollama)", async () => {
      getSessionCostMock.mockResolvedValueOnce({
        costUsd: null,
        hasEstimated: false,
        unpricedTurns: 3,
        inputTokens: 5_000,
        outputTokens: 1_000,
        cacheReadTokens: 0,
        cacheCreationTokens: 0,
      });

      await act(async () => {
        root.render(
          <ContextPopover
            sessionId="s-local"
            onClose={vi.fn()}
            onCompact={vi.fn()}
            onClear={vi.fn()}
          />,
        );
      });

      const el = container.querySelector('[data-testid="context-session-cost"]');
      expect(el?.textContent).toBe("—");
    });
  });
});
