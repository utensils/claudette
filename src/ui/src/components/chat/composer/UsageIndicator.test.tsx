// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type {
  AgentBackendConfig,
  AgentBackendKind,
} from "../../../services/tauri/agentBackends";
import type { UsageSnapshot } from "../../../types/usage";

// Hoisted store state — selectors run against this object via the
// useAppStore mock below.
const appStore = vi.hoisted(() => ({
  agentBackends: [] as AgentBackendConfig[],
  defaultAgentBackendId: "anthropic",
  selectedModel: {} as Record<string, string>,
  selectedModelProvider: {} as Record<string, string>,
  sessionUsage: {} as Record<string, UsageSnapshot>,
  setSessionUsage: vi.fn(),
  clearSessionUsage: vi.fn(),
}));

const pollerMock = vi.hoisted(() => ({
  useSessionUsagePoller: vi.fn(),
}));

vi.mock("../../../stores/useAppStore", () => ({
  useAppStore: <T,>(selector: (state: typeof appStore) => T): T =>
    selector(appStore),
}));

// Stub the poller so the indicator test doesn't try to invoke Tauri.
vi.mock("../../../hooks/useSessionUsagePoller", () => ({
  useSessionUsagePoller: pollerMock.useSessionUsagePoller,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => {
      if (!opts) return key;
      if (typeof opts.defaultValue === "string") return opts.defaultValue;
      return key;
    },
  }),
}));

import { UsageIndicator } from "./UsageIndicator";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function render(
  props: { workspaceId: string | null; sessionId: string | null } = {
    workspaceId: "w1",
    sessionId: "s1",
  },
): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<UsageIndicator {...props} />);
  });
  return container;
}

function makeBackend(
  kind: AgentBackendKind,
  id = `id-${kind}`,
): AgentBackendConfig {
  return {
    id,
    label: kind,
    kind,
    base_url: null,
    enabled: true,
    default_model: null,
    manual_models: [],
    discovered_models: [],
    auth_ref: null,
    capabilities: {
      thinking: false,
      effort: false,
      fast_mode: false,
      one_m_context: false,
      tools: true,
      vision: false,
    },
    context_window_default: 0,
    model_discovery: false,
    has_secret: false,
    runtime_harness: null,
  };
}

function makeSnapshot(overrides: Partial<UsageSnapshot> = {}): UsageSnapshot {
  return {
    provider_kind: "codex_native",
    source_label: "Codex Plus",
    buckets: [
      {
        key: "local_session",
        label: "This session",
        utilization: 0,
        primary_text: "12.4k tok",
        secondary_text: null,
        is_bounded: false,
        exhausted: false,
      },
    ],
    note: "Local tracking — based on tokens recorded by Claudette per turn.",
    fetched_at_ms: Date.now(),
    ...overrides,
  };
}

beforeEach(() => {
  appStore.agentBackends = [];
  appStore.defaultAgentBackendId = "anthropic";
  appStore.selectedModel = {};
  appStore.selectedModelProvider = {};
  appStore.sessionUsage = {};
  pollerMock.useSessionUsagePoller.mockClear();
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

describe("UsageIndicator", () => {
  it("hides when sessionId is null", async () => {
    const container = await render({ workspaceId: "w1", sessionId: null });
    expect(container.querySelector("button")).toBeNull();
  });

  it("falls back to the first loaded backend when the configured default is absent", async () => {
    // Mirrors the send/runtime fallback chain. If the loaded backend
    // list contains only Codex (or a remote/default-only backend),
    // the usage meter should not silently fall back to Claude.
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.defaultAgentBackendId = "anthropic";
    appStore.selectedModelProvider = {};
    appStore.sessionUsage = { s1: makeSnapshot() };
    const container = await render();
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.className).not.toContain("disabled");
    expect(pollerMock.useSessionUsagePoller).toHaveBeenCalledWith(
      expect.objectContaining({
        backend: expect.objectContaining({ id: "codex", kind: "codex_native" }),
        mode: "active",
      }),
    );
  });

  it("uses the configured default backend when the session has no saved provider", async () => {
    appStore.agentBackends = [makeBackend("anthropic", "anthropic")];
    await render();
    expect(pollerMock.useSessionUsagePoller).toHaveBeenCalledWith(
      expect.objectContaining({
        backend: expect.objectContaining({ id: "anthropic", kind: "anthropic" }),
        mode: "active",
      }),
    );
  });

  it("renders the live meter for a default Codex backend", async () => {
    appStore.agentBackends = [
      makeBackend("anthropic", "anthropic"),
      makeBackend("codex_native", "codex"),
    ];
    appStore.defaultAgentBackendId = "codex";
    appStore.selectedModelProvider = {};
    appStore.sessionUsage = { s1: makeSnapshot() };

    const container = await render();
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.className).not.toContain("disabled");
    expect(pollerMock.useSessionUsagePoller).toHaveBeenCalledWith(
      expect.objectContaining({
        backend: expect.objectContaining({ id: "codex", kind: "codex_native" }),
        mode: "active",
      }),
    );
  });

  it("renders the live meter for a default OpenRouter backend", async () => {
    const openrouter = {
      ...makeBackend("custom_openai", "openrouter"),
      label: "OpenRouter",
      base_url: "https://openrouter.ai/api/v1",
    };
    appStore.agentBackends = [
      makeBackend("anthropic", "anthropic"),
      openrouter,
    ];
    appStore.defaultAgentBackendId = "openrouter";
    appStore.selectedModelProvider = {};
    appStore.sessionUsage = {
      s1: makeSnapshot({
        provider_kind: "custom_openai",
        source_label: "OpenRouter",
      }),
    };

    const container = await render();
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.className).not.toContain("disabled");
    expect(pollerMock.useSessionUsagePoller).toHaveBeenCalledWith(
      expect.objectContaining({
        backend: expect.objectContaining({
          id: "openrouter",
          kind: "custom_openai",
          base_url: "https://openrouter.ai/api/v1",
        }),
        mode: "active",
      }),
    );
  });

  it("renders the live Claude meter with no opt-in", async () => {
    appStore.agentBackends = [makeBackend("anthropic", "anthropic")];
    appStore.selectedModelProvider = { s1: "anthropic" };
    appStore.sessionUsage = {
      s1: makeSnapshot({
        provider_kind: "anthropic",
        source_label: "Max",
        buckets: [
          {
            key: "session_5h",
            label: "Session (5h)",
            utilization: 0.42,
            primary_text: "42%",
            secondary_text: null,
            is_bounded: true,
            exhausted: false,
          },
        ],
      }),
    };
    const container = await render();
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.className).not.toContain("disabled");
    expect(button?.textContent).toContain("42%");
  });

  it("renders nothing for Codex Native without a snapshot yet", async () => {
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.selectedModelProvider = { s1: "codex" };
    const container = await render();
    expect(container.querySelector("button")).toBeNull();
  });

  it("renders empty state when the snapshot has no buckets yet", async () => {
    // Brand-new local-aggregate session with zero recorded turns: the
    // snapshot loads but `buckets` is empty. The indicator must still
    // render so users can open the popover and read `snapshot.note`.
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.selectedModelProvider = { s1: "codex" };
    appStore.sessionUsage = {
      s1: makeSnapshot({
        buckets: [],
        note: "No turns recorded yet for this session.",
      }),
    };
    const container = await render();
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.textContent).toContain("—");
    // Popover should open and show the note.
    await act(async () => button!.click());
    const dialog = document.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.textContent).toContain("No turns recorded yet");
  });

  it("renders the active meter for Codex Native once the snapshot lands", async () => {
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.selectedModelProvider = { s1: "codex" };
    appStore.sessionUsage = { s1: makeSnapshot() };
    const container = await render();
    const button = container.querySelector("button");
    expect(button).not.toBeNull();
    expect(button?.textContent).toContain("12.4k tok");
    expect(button?.className).not.toContain("disabled");
  });

  it("fills the bar neutrally, not coral, below the warn band", async () => {
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.selectedModelProvider = { s1: "codex" };
    const fillStyle = async (snapshot: UsageSnapshot) => {
      appStore.sessionUsage = { s1: snapshot };
      const container = await render();
      return container.querySelector("button div div")?.getAttribute("style") ?? "";
    };

    const bounded = await fillStyle(
      makeSnapshot({
        buckets: [
          {
            key: "five_hour",
            label: "5h limit",
            utilization: 0.56,
            primary_text: "56%",
            secondary_text: null,
            is_bounded: true,
            exhausted: false,
          },
        ],
      }),
    );
    expect(bounded).toContain("var(--data-base)");
    expect(bounded).not.toContain("accent-primary");

    // Unbounded (local token tally): a dim full bar, still neutral.
    const unbounded = await fillStyle(makeSnapshot());
    expect(unbounded).toContain("var(--data-base)");
    expect(unbounded).not.toContain("accent-primary");
  });

  it("opens and closes the popover on click", async () => {
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.selectedModelProvider = { s1: "codex" };
    appStore.sessionUsage = { s1: makeSnapshot() };
    const container = await render();
    const button = container.querySelector("button")!;

    await act(async () => button.click());
    expect(button.getAttribute("aria-expanded")).toBe("true");
    expect(document.querySelector('[role="dialog"]')).not.toBeNull();

    await act(async () => button.click());
    expect(button.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });

  it("passes the selected OpenRouter model to the usage poller", async () => {
    const openrouter = makeBackend("custom_openai", "openrouter");
    appStore.agentBackends = [openrouter];
    appStore.selectedModelProvider = { s1: "openrouter" };
    appStore.selectedModel = { s1: "openrouter/anthropic/claude-sonnet-4" };
    appStore.sessionUsage = {
      s1: makeSnapshot({
        provider_kind: "custom_openai",
        source_label: "OpenRouter",
      }),
    };

    await render();

    expect(pollerMock.useSessionUsagePoller).toHaveBeenCalledWith(
      expect.objectContaining({
        backend: expect.objectContaining({
          id: "openrouter",
          kind: "custom_openai",
          default_model: "openrouter/anthropic/claude-sonnet-4",
        }),
      }),
    );
  });

  it("closes the popover on Escape", async () => {
    appStore.agentBackends = [makeBackend("codex_native", "codex")];
    appStore.selectedModelProvider = { s1: "codex" };
    appStore.sessionUsage = { s1: makeSnapshot() };
    const container = await render();
    const button = container.querySelector("button")!;

    await act(async () => button.click());
    expect(document.querySelector('[role="dialog"]')).not.toBeNull();

    await act(async () => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
});
