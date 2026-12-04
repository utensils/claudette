// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { UsageSnapshot } from "../../types/usage";

const serviceMocks = vi.hoisted(() => ({
  getAccountUsage: vi.fn(),
}));

vi.mock("../../services/tauri", () => serviceMocks);

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { AccountUsageCard } from "./AccountUsageCard";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLElement | null = null;

async function render(props: Parameters<typeof AccountUsageCard>[0]) {
  if (!container) {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  }
  await act(async () => {
    root!.render(<AccountUsageCard {...props} />);
  });
  await act(async () => {
    await Promise.resolve();
  });
  return container;
}

const codexSnapshot: UsageSnapshot = {
  provider_kind: "codex_native",
  source_label: "Codex Plus",
  buckets: [
    {
      key: "codex_primary",
      label: "Session (5h)",
      utilization: 0.3,
      primary_text: "30%",
      secondary_text: "resets in 2h 0m",
      is_bounded: true,
      exhausted: false,
    },
  ],
  note: null,
  fetched_at_ms: Date.now(),
};

beforeEach(() => {
  serviceMocks.getAccountUsage.mockReset();
});

afterEach(async () => {
  await act(async () => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

describe("AccountUsageCard", () => {
  it("renders plan quotas and the plan label", async () => {
    serviceMocks.getAccountUsage.mockResolvedValue(codexSnapshot);
    const el = await render({ provider: "codex" });
    expect(serviceMocks.getAccountUsage).toHaveBeenCalledWith("codex", false);
    expect(el.textContent).toContain("usage_provider_codex");
    expect(el.textContent).toContain("Codex Plus");
    expect(el.textContent).toContain("30%");
    expect(el.textContent).toContain("resets in 2h 0m");
  });

  it("shows the unavailable message when the provider reports nothing", async () => {
    serviceMocks.getAccountUsage.mockResolvedValue(null);
    const el = await render({ provider: "antigravity" });
    expect(el.textContent).toContain("usage_antigravity_unavailable");
  });

  it("forces a refresh only when the refresh token changes", async () => {
    serviceMocks.getAccountUsage.mockResolvedValue(codexSnapshot);
    await render({ provider: "codex", refreshToken: 0 });
    await render({ provider: "codex", refreshToken: 1 });
    expect(serviceMocks.getAccountUsage.mock.calls).toEqual([
      ["codex", false],
      ["codex", true],
    ]);
  });
});
