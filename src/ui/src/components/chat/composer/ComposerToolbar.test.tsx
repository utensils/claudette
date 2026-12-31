// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

interface MockState {
  selectedModel: Record<string, string>;
  selectedModelProvider: Record<string, string>;
  disable1mContext: boolean;
  planMode: Record<string, boolean>;
  modelSelectorOpen: boolean;
  keybindings: Record<string, unknown>;
  claudeFlagsByWorkspace: Record<string, { resolved: string[] } | undefined>;
  runsByFactory: Record<string, never[]>;
  setSelectedModel: ReturnType<typeof vi.fn>;
  setFastMode: ReturnType<typeof vi.fn>;
  setThinkingEnabled: ReturnType<typeof vi.fn>;
  setPlanMode: ReturnType<typeof vi.fn>;
  setEffortLevel: ReturnType<typeof vi.fn>;
  setChromeEnabled: ReturnType<typeof vi.fn>;
  setShowThinkingBlocks: ReturnType<typeof vi.fn>;
  setModelSelectorOpen: ReturnType<typeof vi.fn>;
  loadWorkspaceClaudeFlags: ReturnType<typeof vi.fn>;
}

const appStore = vi.hoisted(
  () =>
    ({
      selectedModel: { s1: "opus" },
      selectedModelProvider: { s1: "anthropic" },
      disable1mContext: false,
      planMode: { s1: false },
      modelSelectorOpen: false,
      keybindings: {},
      claudeFlagsByWorkspace: { w1: { resolved: [] } },
      runsByFactory: {},
      setSelectedModel: vi.fn(),
      setFastMode: vi.fn(),
      setThinkingEnabled: vi.fn(),
      setPlanMode: vi.fn(),
      setEffortLevel: vi.fn(),
      setChromeEnabled: vi.fn(),
      setShowThinkingBlocks: vi.fn(),
      setModelSelectorOpen: vi.fn(),
      loadWorkspaceClaudeFlags: vi.fn(),
    }) satisfies MockState as MockState,
);

const serviceMocks = vi.hoisted(() => ({
  getAppSetting: vi.fn((_key: string) => Promise.resolve(null as string | null)),
}));

vi.mock("../../../stores/useAppStore", () => ({
  useAppStore: <T,>(selector: (state: MockState) => T): T => selector(appStore),
}));

vi.mock("../../../services/tauri", () => ({
  getAppSetting: serviceMocks.getAppSetting,
}));

vi.mock("../useModelRegistry", () => ({
  useModelRegistry: () => [
    {
      id: "opus",
      providerId: "anthropic",
      label: "Opus",
      supportsFastMode: false,
      supportsEffort: true,
    },
    {
      id: "gemini-4-neon",
      providerId: "antigravity",
      providerKind: "antigravity",
      providerLabel: "Antigravity",
      label: "Gemini 4 Neon",
      supportsFastMode: false,
      supportsEffort: true,
    },
    {
      id: "gpt-6.2-sol",
      providerId: "codex",
      providerKind: "codex_native",
      providerLabel: "Codex",
      label: "GPT-6.2 Sol",
      supportsFastMode: true,
      supportsEffort: true,
    },
    {
      id: "llama3.3",
      providerId: "ollama",
      providerKind: "ollama",
      providerLabel: "Ollama",
      label: "llama3.3",
      supportsFastMode: false,
      supportsEffort: false,
    },
  ],
}));

vi.mock("../ModelSelector", async () => {
  const actual =
    await vi.importActual<typeof import("../ModelSelector")>("../ModelSelector");
  return {
    ...actual,
    ModelSelector: () => <div data-testid="model-selector" />,
  };
});

const modelAccess = vi.hoisted(() => ({
  current: undefined as
    | { badges: Record<string, string>; checked_at_ms: number | null; error: string | null }
    | undefined,
}));

vi.mock("../useModelAccess", () => ({
  useModelAccess: () => modelAccess.current,
}));

vi.mock("../applySelectedModel", () => ({
  applySelectedModel: vi.fn(() => Promise.resolve()),
}));

vi.mock("../planModePersistence", () => ({
  applyPlanModeMountDefault: vi.fn(),
  setPlanModeAndPersist: vi.fn(() => Promise.resolve()),
}));

vi.mock("./ReasoningPill", () => ({
  ReasoningPill: ({ disabled }: { disabled: boolean }) => (
    <button type="button" disabled={disabled} data-testid="reasoning-pill">
      Thinking
    </button>
  ),
}));

vi.mock("./ClaudeAccountPill", () => ({
  ClaudeAccountPill: () => null,
}));

vi.mock("./OverflowMenu", () => ({
  OverflowMenu: ({
    configDisabled,
    sendDisabled,
  }: {
    configDisabled: boolean;
    sendDisabled: boolean;
  }) => (
    <button
      type="button"
      disabled={configDisabled}
      data-send-disabled={String(sendDisabled)}
      data-testid="overflow-menu"
    >
      More options
    </button>
  ),
}));

import { ComposerToolbar, formatComposerModelLabel } from "./ComposerToolbar";

(
  globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function renderToolbar(props: {
  configDisabled?: boolean;
  sendDisabled?: boolean;
  isRunning?: boolean;
}): Promise<{ container: HTMLElement; root: Root }> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);

  await act(async () => {
    root.render(
      <ComposerToolbar
        sessionId="s1"
        workspaceId="w1"
        repoId="r1"
        configDisabled={props.configDisabled ?? false}
        sendDisabled={props.sendDisabled ?? false}
        isRunning={props.isRunning ?? false}
        isRemote={false}
      />,
    );
    await Promise.resolve();
    await Promise.resolve();
  });

  return { container, root };
}

function buttonByText(container: HTMLElement, text: string): HTMLButtonElement {
  const button = Array.from(container.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(text),
  );
  if (!button) throw new Error(`Button "${text}" not found`);
  return button;
}

beforeEach(() => {
  serviceMocks.getAppSetting.mockReset();
  serviceMocks.getAppSetting.mockImplementation(() => Promise.resolve(null));
  appStore.setSelectedModel.mockClear();
  appStore.setPlanMode.mockClear();
  appStore.selectedModel = { s1: "opus" };
  appStore.selectedModelProvider = { s1: "anthropic" };
  appStore.planMode = { s1: false };
  modelAccess.current = undefined;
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

describe("ComposerToolbar disable semantics", () => {
  it("keeps config controls enabled when only sending is blocked", async () => {
    const { container } = await renderToolbar({ sendDisabled: true });

    expect(buttonByText(container, "Opus").disabled).toBe(false);
    expect(buttonByText(container, "Plan").disabled).toBe(false);
    expect(buttonByText(container, "Thinking").disabled).toBe(false);
    expect(buttonByText(container, "More options").disabled).toBe(false);
    expect(
      buttonByText(container, "More options").dataset.sendDisabled,
    ).toBe("true");
  });

  it("locks config controls when configuration changes are blocked", async () => {
    const { container } = await renderToolbar({ configDisabled: true });

    expect(buttonByText(container, "Opus").disabled).toBe(true);
    expect(buttonByText(container, "Plan").disabled).toBe(true);
    expect(buttonByText(container, "Thinking").disabled).toBe(true);
    expect(buttonByText(container, "More options").disabled).toBe(true);
  });

  it("keeps running-turn session mutations locked", async () => {
    const { container } = await renderToolbar({ isRunning: true });

    expect(buttonByText(container, "Opus").disabled).toBe(true);
    expect(buttonByText(container, "Plan").disabled).toBe(true);
    expect(buttonByText(container, "Thinking").disabled).toBe(true);
  });
});

describe("formatComposerModelLabel", () => {
  it("omits provider prefixes for Claude, Codex, and Antigravity models", () => {
    expect(
      formatComposerModelLabel({ label: "Opus 5.5" }, "opus"),
    ).toBe("Opus 5.5");
    expect(
      formatComposerModelLabel(
        {
          label: "Gemini 4 Neon",
          providerId: "antigravity",
          providerKind: "antigravity",
          providerLabel: "Antigravity",
        },
        "gemini-4-neon",
      ),
    ).toBe("Gemini 4 Neon");
    expect(
      formatComposerModelLabel(
        {
          label: "GPT-6.2 Sol",
          providerId: "codex",
          providerKind: "codex_native",
          providerLabel: "Codex",
        },
        "gpt-6.2-sol",
      ),
    ).toBe("GPT-6.2 Sol");
  });

  it("keeps provider prefixes for third-party and custom backends", () => {
    expect(
      formatComposerModelLabel(
        {
          label: "llama3.3",
          providerId: "ollama",
          providerKind: "ollama",
          providerLabel: "Ollama",
        },
        "llama3.3",
      ),
    ).toBe("Ollama / llama3.3");
    expect(
      formatComposerModelLabel(
        {
          label: "GPT-5",
          providerId: "openai-1",
          providerKind: "openai_api",
          providerLabel: "OpenAI API",
        },
        "gpt-5",
      ),
    ).toBe("OpenAI API / GPT-5");
  });

  it("falls back to the raw model id when not in the registry", () => {
    expect(formatComposerModelLabel(undefined, "custom-model")).toBe(
      "custom-model",
    );
  });
});

describe("ComposerToolbar model pill label", () => {
  const cvp = {
    badges: { "claude-opus-5-6": "CVP: Defense Access" },
    checked_at_ms: 1,
    error: null,
  };

  it("adds the access program to the Claude model it covers", async () => {
    modelAccess.current = cvp;
    const { container } = await renderToolbar({});
    expect(buttonByText(container, "Opus").textContent).toContain("CVP");
  });

  it("shows no program for another model or another provider", async () => {
    modelAccess.current = { ...cvp, badges: { "claude-sonnet-5-6": "CVP: Defense Access" } };
    const claude = await renderToolbar({});
    expect(buttonByText(claude.container, "Opus").textContent).not.toContain("CVP");

    modelAccess.current = cvp;
    appStore.selectedModelProvider = { s1: "openai-1" };
    const other = await renderToolbar({});
    expect(other.container.textContent).not.toContain("CVP");
  });

  it("renders Antigravity model labels without the provider prefix", async () => {
    appStore.selectedModel = { s1: "gemini-4-neon" };
    appStore.selectedModelProvider = { s1: "antigravity" };
    serviceMocks.getAppSetting.mockImplementation((key: string) => {
      if (key === "model:s1") return Promise.resolve("gemini-4-neon");
      if (key === "model_provider:s1") return Promise.resolve("antigravity");
      return Promise.resolve(null);
    });

    const { container } = await renderToolbar({});
    const button = buttonByText(container, "Gemini 4 Neon");
    expect(button.textContent).toBe("Gemini 4 Neon");
    expect(button.textContent).not.toContain("Antigravity /");
  });

  it("renders Codex model labels without the provider prefix", async () => {
    appStore.selectedModel = { s1: "gpt-6.2-sol" };
    appStore.selectedModelProvider = { s1: "codex" };
    serviceMocks.getAppSetting.mockImplementation((key: string) => {
      if (key === "model:s1") return Promise.resolve("gpt-6.2-sol");
      if (key === "model_provider:s1") return Promise.resolve("codex");
      return Promise.resolve(null);
    });

    const { container } = await renderToolbar({});
    const button = buttonByText(container, "GPT-6.2 Sol");
    expect(button.textContent).toBe("GPT-6.2 Sol");
    expect(button.textContent).not.toContain("Codex /");
  });

  it("keeps the provider prefix for alternative backends such as Ollama", async () => {
    appStore.selectedModel = { s1: "llama3.3" };
    appStore.selectedModelProvider = { s1: "ollama" };
    serviceMocks.getAppSetting.mockImplementation((key: string) => {
      if (key === "model:s1") return Promise.resolve("llama3.3");
      if (key === "model_provider:s1") return Promise.resolve("ollama");
      return Promise.resolve(null);
    });

    const { container } = await renderToolbar({});
    const button = buttonByText(container, "Ollama / llama3.3");
    expect(button.textContent).toBe("Ollama / llama3.3");
  });
});
