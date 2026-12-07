// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const appStore = vi.hoisted(() => ({
  claudeCodeUsage: null,
  setClaudeCodeUsage: vi.fn(),
}));

const serviceMocks = vi.hoisted(() => ({
  getClaudeCodeUsage: vi.fn(),
  openUsageSettings: vi.fn(() => Promise.resolve()),
  claudeAuthLogin: vi.fn(() => Promise.resolve()),
  cancelClaudeAuthLogin: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../stores/useAppStore", () => ({
  useAppStore: <T,>(selector: (state: typeof appStore) => T): T =>
    selector(appStore),
}));

vi.mock("../../services/tauri", () => serviceMocks);

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string) => key,
  }),
}));

import { ClaudeUsageCard, claudeUsageBuckets } from "./ClaudeUsageCard";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function renderCard(): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<ClaudeUsageCard />);
  });
  await act(async () => {
    await Promise.resolve();
  });
  return container;
}

describe("ClaudeUsageCard auth failures", () => {
  beforeEach(() => {
    appStore.claudeCodeUsage = null;
    appStore.setClaudeCodeUsage.mockClear();
    serviceMocks.getClaudeCodeUsage.mockReset();
    document.body.innerHTML = "";
  });

  afterEach(async () => {
    for (const root of mountedRoots.splice(0).reverse()) {
      await act(async () => {
        root.unmount();
      });
    }
    for (const container of mountedContainers.splice(0)) {
      container.remove();
    }
  });

  it("renders the shared auth panel for Claude Code auth errors", async () => {
    serviceMocks.getClaudeCodeUsage.mockRejectedValue(
      new Error("Token refresh failed: HTTP 401"),
    );

    const container = await renderCard();

    expect(container.textContent).toContain("auth_panel_title");
    expect(container.textContent).toContain("Token refresh failed: HTTP 401");
  });
});

describe("claudeUsageBuckets", () => {
  it("maps present limits to bounded buckets in display order", () => {
    const buckets = claudeUsageBuckets(
      {
        subscription_type: "max",
        rate_limit_tier: null,
        fetched_at: 0,
        usage: {
          five_hour: { utilization: 42.7, resets_at: "2999-01-01T00:00:00Z" },
          seven_day: null,
          seven_day_sonnet: null,
          seven_day_opus: { utilization: 100, resets_at: "2999-01-01T00:00:00Z" },
          extra_usage: null,
        },
      },
      {
        session: "usage_limit_session",
        weekAll: "usage_limit_week_all",
        weekSonnet: "usage_limit_week_sonnet",
        weekOpus: "usage_limit_week_opus",
        weekModel: (model) => `usage_limit_week_model:${model}`,
        sessionModel: (model) => `usage_limit_session_model:${model}`,
        pctUsed: (pct) => `usage_pct_used:${pct}`,
      },
    );
    expect(buckets.map((b) => b.key)).toEqual(["session_5h", "week_opus"]);
    expect(buckets[0]).toMatchObject({
      label: "usage_limit_session",
      primary_text: "usage_pct_used:42",
      is_bounded: true,
      exhausted: false,
    });
    expect(buckets[0].utilization).toBeCloseTo(0.427);
    expect(buckets[1].exhausted).toBe(true);
  });

  it("appends unmodelled per-model limits after the named ones", () => {
    const limit = { utilization: 31.4, resets_at: "2999-01-01T00:00:00Z" };
    const buckets = claudeUsageBuckets(
      {
        subscription_type: "max",
        rate_limit_tier: null,
        fetched_at: 0,
        usage: {
          five_hour: null,
          seven_day: { utilization: 64, resets_at: "2999-01-01T00:00:00Z" },
          seven_day_sonnet: null,
          seven_day_opus: null,
          extra_usage: null,
          other_limits: [
            { key: "five_hour_fable", ...limit },
            { key: "seven_day_fable", ...limit },
            { key: "monthly_oauth_apps", ...limit },
          ],
        },
      },
      {
        session: "usage_limit_session",
        weekAll: "usage_limit_week_all",
        weekSonnet: "usage_limit_week_sonnet",
        weekOpus: "usage_limit_week_opus",
        weekModel: (model) => `usage_limit_week_model:${model}`,
        sessionModel: (model) => `usage_limit_session_model:${model}`,
        pctUsed: (pct) => `usage_pct_used:${pct}`,
      },
    );
    expect(buckets.map((b) => [b.key, b.label])).toEqual([
      ["week_all", "usage_limit_week_all"],
      ["session_5h_fable", "usage_limit_session_model:Fable"],
      ["week_fable", "usage_limit_week_model:Fable"],
      ["monthly_oauth_apps", "Monthly Oauth Apps"],
    ]);
    expect(buckets[2].primary_text).toBe("usage_pct_used:31");
  });
});
