// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { AgentBackendConfig } from "../../services/tauri";
import type { ClaudeCodeUsage, UsageSnapshot } from "../../types/usage";

const serviceMocks = vi.hoisted(() => ({
  getAccountUsage: vi.fn(),
  getClaudeCodeUsage: vi.fn(),
  openUsageSettings: vi.fn(),
}));

vi.mock("../../services/tauri", () => serviceMocks);

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { useAppStore } from "../../stores/useAppStore";
import { UsageLeftCard } from "./UsageLeftCard";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

function backend(overrides: Partial<AgentBackendConfig> = {}): AgentBackendConfig {
  return {
    id: "backend-id",
    label: "Backend",
    kind: "openai_api",
    base_url: null,
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [],
    auth_ref: null,
    capabilities: {
      thinking: true,
      effort: true,
      fast_mode: true,
      one_m_context: false,
      tools: true,
      vision: false,
    },
    context_window_default: 200_000,
    model_discovery: true,
    has_secret: false,
    ...overrides,
  };
}

const claudeUsage: ClaudeCodeUsage = {
  subscription_type: "max",
  rate_limit_tier: null,
  usage: {
    five_hour: { utilization: 38, resets_at: Date.now() + 3_600_000 },
    seven_day: { utilization: 59, resets_at: Date.now() + 86_400_000 },
    seven_day_sonnet: null,
    seven_day_opus: { utilization: 82, resets_at: Date.now() + 86_400_000 },
    extra_usage: null,
  },
  fetched_at: Date.now(),
};

const codexSnapshot: UsageSnapshot = {
  provider_kind: "codex_native",
  source_label: "Codex Plus",
  buckets: [
    {
      key: "codex_primary",
      label: "Session (5h)",
      utilization: 0.09,
      primary_text: "9%",
      secondary_text: "resets in 3h 12m",
      is_bounded: true,
      exhausted: false,
    },
    {
      key: "codex_secondary",
      label: "Weekly",
      utilization: 0.46,
      primary_text: "46%",
      secondary_text: "resets in 4d",
      is_bounded: true,
      exhausted: false,
    },
  ],
  note: null,
  fetched_at_ms: Date.now(),
};

let root: Root | null = null;
let container: HTMLElement | null = null;

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

async function render() {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  await act(async () => {
    root!.render(<UsageLeftCard />);
  });
  await flush();
  return container;
}

beforeEach(() => {
  serviceMocks.getAccountUsage.mockReset().mockResolvedValue(codexSnapshot);
  serviceMocks.getClaudeCodeUsage.mockReset().mockResolvedValue(claudeUsage);
  useAppStore.setState({
    claudeCodeUsage: null,
    accountUsage: {},
    agentBackends: [backend({ id: "codex", kind: "codex_native" })],
    codexEnabled: true,
    alternativeBackendsEnabled: false,
    dashboardUsageExpanded: true,
  });
});

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
});

describe("UsageLeftCard expanded", () => {
  it("leads each provider with its tightest window as percent left", async () => {
    const el = await render();
    const figures = [...el.querySelectorAll("[class*='num']")].map((n) => n.textContent);
    // Claude: Opus at 82% used is tightest -> 18% left. Codex: weekly 46% used -> 54% left.
    expect(figures).toEqual(["18%", "54%"]);
    expect(el.textContent).toContain("usage_limit_week_opus");
  });

  it("stores account readings for the sidebar footer", async () => {
    await render();
    expect(useAppStore.getState().accountUsage.codex).toEqual(codexSnapshot);
  });

  it("reads from the cache on open and forces a re-read on Refresh", async () => {
    const el = await render();
    expect(serviceMocks.getAccountUsage).toHaveBeenCalledWith("codex", false);
    const refresh = [...el.querySelectorAll("button")].find((b) =>
      b.textContent?.includes("usage_panel_refresh"),
    );
    await act(async () => {
      refresh!.click();
    });
    await flush();
    expect(serviceMocks.getAccountUsage).toHaveBeenLastCalledWith("codex", true);
  });

  it("hides providers that are not set up", async () => {
    useAppStore.setState({ agentBackends: [] });
    await render();
    expect(serviceMocks.getAccountUsage).not.toHaveBeenCalled();
  });

  it("shows the last reading while a new one runs", async () => {
    useAppStore.setState({ accountUsage: { codex: codexSnapshot } });
    serviceMocks.getAccountUsage.mockReturnValue(new Promise(() => {}));
    const el = await render();
    expect(el.textContent).not.toContain("usage_left_reading");
    expect(el.textContent).toContain("54%");
  });

  it("says why a provider can't report instead of showing bars", async () => {
    serviceMocks.getAccountUsage.mockResolvedValue(null);
    const el = await render();
    expect(el.textContent).toContain("usage_codex_unavailable");
  });
});

describe("UsageLeftCard collapsed", () => {
  beforeEach(() => {
    useAppStore.setState({ dashboardUsageExpanded: false });
  });

  it("starts collapsed by default", () => {
    // The slice default, not the test override, decides the first view.
    expect(useAppStore.getInitialState().dashboardUsageExpanded).toBe(false);
  });

  it("shows one segment per provider with its tightest window", async () => {
    const el = await render();
    const pcts = [...el.querySelectorAll("[class*='segPct']")].map((n) => n.textContent);
    expect(pcts).toEqual(["18%usage_left_word", "54%usage_left_word"]);
    expect(el.querySelectorAll("[class*='cell']")).toHaveLength(0);
  });

  it("names every window in each segment's label", async () => {
    const el = await render();
    const claude = el.querySelector("button[class*='segButton']");
    expect(claude).not.toBeNull();
    // Tightest first, then the other two Claude windows.
    expect(claude!.getAttribute("aria-label")!.split("\n")).toHaveLength(3);
  });

  it("opens the Usage panel from a segment", async () => {
    const el = await render();
    const seg = el.querySelector<HTMLButtonElement>("button[class*='segButton']");
    act(() => seg!.click());
    expect(useAppStore.getState().activeModal).toBe("usage");
  });

  it("expands and collapses without forcing a re-read", async () => {
    const el = await render();
    const expand = el.querySelector<HTMLButtonElement>("button[aria-expanded='false']");
    await act(async () => expand!.click());
    await flush();
    expect(useAppStore.getState().dashboardUsageExpanded).toBe(true);
    expect(el.querySelectorAll("[class*='num']").length).toBeGreaterThan(0);
    const collapse = el.querySelector<HTMLButtonElement>("button[aria-expanded='true']");
    await act(async () => collapse!.click());
    await flush();
    expect(useAppStore.getState().dashboardUsageExpanded).toBe(false);
    for (const call of serviceMocks.getAccountUsage.mock.calls) expect(call[1]).toBe(false);
  });

  it("Refresh forces a re-read from the strip", async () => {
    const el = await render();
    const refresh = el.querySelector<HTMLButtonElement>("button[aria-label='usage_panel_refresh']");
    await act(async () => refresh!.click());
    await flush();
    expect(serviceMocks.getAccountUsage).toHaveBeenLastCalledWith("codex", true);
  });

  it("shows a short line when Claude is signed out", async () => {
    serviceMocks.getClaudeCodeUsage.mockRejectedValue("unauthenticated (code 401)");
    const el = await render();
    expect(el.textContent).toContain("usage_left_signed_out_short");
    expect(el.textContent).not.toContain("usage_left_claude_signed_out");
    const signIn = [...el.querySelectorAll("button")].find(
      (b) => b.textContent === "usage_left_sign_in",
    );
    act(() => signIn!.click());
    expect(useAppStore.getState().activeModal).toBe("usage");
  });
});
