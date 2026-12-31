// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentBackendConfig, ClaudeAuthStatus } from "../../../services/tauri";

const capabilities = {
  thinking: true,
  effort: true,
  fast_mode: true,
  one_m_context: false,
  tools: true,
  vision: false,
};

const appStore = vi.hoisted(() => ({
  alternativeBackendsEnabled: true,
  alternativeBackendsAvailable: true,
  setAlternativeBackendsEnabled: vi.fn(),
  codexEnabled: true,
  setCodexEnabled: vi.fn(),
  antigravityEnabled: true,
  setAntigravityEnabled: vi.fn(),
  agentBackends: [] as AgentBackendConfig[],
  setAgentBackends: vi.fn((backends: AgentBackendConfig[]) => {
    appStore.agentBackends = backends;
  }),
  setDefaultAgentBackendId: vi.fn(),
  selectedModel: {} as Record<string, string>,
  selectedModelProvider: {} as Record<string, string>,
  setSelectedModel: vi.fn(),
  setSelectedModelProvider: vi.fn(),
  clearAgentQuestion: vi.fn(),
  clearPlanApproval: vi.fn(),
  clearAgentApproval: vi.fn(),
  settingsFocus: null as string | null,
  clearSettingsFocus: vi.fn(),
  claudeAuthFailure: null as { messageId: string | null; error: string } | null,
  setClaudeAuthFailure: vi.fn(),
  setResolvedClaudeAuthFailureMessageId: vi.fn(),
  claudeAuthMethod: null as string | null,
  setClaudeAuthMethod: vi.fn((method: string | null) => {
    appStore.claudeAuthMethod = method;
  }),
}));

const serviceMocks = vi.hoisted(() => ({
  getAppSetting: vi.fn((_key: string) => Promise.resolve(null as string | null)),
  setAppSetting: vi.fn(() => Promise.resolve()),
  deleteAppSetting: vi.fn(() => Promise.resolve()),
  listAppSettingsWithPrefix: vi.fn((_prefix: string) =>
    Promise.resolve([] as [string, string][]),
  ),
  listAgentBackends: vi.fn(() =>
    Promise.resolve({
      backends: [] as AgentBackendConfig[],
      default_backend_id: "anthropic",
      warnings: [],
    }),
  ),
  saveAgentBackend: vi.fn((backend: AgentBackendConfig) =>
    Promise.resolve([backend]),
  ),
  saveAgentBackendSecret: vi.fn(() => Promise.resolve()),
  refreshAgentBackendModels: vi.fn(() => Promise.resolve([])),
  resetAgentSession: vi.fn(() => Promise.resolve()),
  testAgentBackend: vi.fn(() =>
    Promise.resolve({ ok: true, message: "OK", backends: [] as AgentBackendConfig[] }),
  ),
  launchCodexLogin: vi.fn(() => Promise.resolve()),
  launchAntigravityLogin: vi.fn(() => Promise.resolve()),
  deleteAgentBackend: vi.fn(() => Promise.resolve([] as AgentBackendConfig[])),
  defaultHarnessForKind: (kind: AgentBackendConfig["kind"]) => {
    switch (kind) {
      case "anthropic":
      case "custom_anthropic":
      case "codex_subscription":
      case "openai_api":
      case "custom_openai":
      case "ollama":
        return "claude_code" as const;
      case "codex_native":
        return "codex_app_server" as const;
      case "antigravity":
        return "antigravity_acp" as const;
      case "grok":
      case "custom_acp":
        return "acp" as const;
    }
  },
  availableHarnessesForKind: (kind: AgentBackendConfig["kind"]) => {
    switch (kind) {
      case "anthropic":
      case "custom_anthropic":
      case "codex_subscription":
      case "openai_api":
      case "custom_openai":
      case "ollama":
        return ["claude_code"] as const;
      case "codex_native":
        return ["codex_app_server"] as const;
      case "antigravity":
        return ["antigravity_acp"] as const;
      case "grok":
      case "custom_acp":
        return ["acp"] as const;
    }
  },
  effectiveHarness: (backend: AgentBackendConfig) => {
    if (backend.runtime_harness) return backend.runtime_harness;
    // Mirror of defaultHarnessForKind — small enough to inline.
    switch (backend.kind) {
      case "anthropic":
      case "custom_anthropic":
      case "codex_subscription":
      case "openai_api":
      case "custom_openai":
      case "ollama":
        return "claude_code" as const;
      case "codex_native":
        return "codex_app_server" as const;
      case "antigravity":
        return "antigravity_acp" as const;
      case "grok":
      case "custom_acp":
        return "acp" as const;
    }
  },
  getClaudeAuthStatus: vi.fn<() => Promise<ClaudeAuthStatus>>(() =>
    Promise.resolve({
      state: "signed_out",
      loggedIn: false,
      verified: false,
      authMethod: null,
      apiProvider: null,
      message: null,
    }),
  ),
  claudeAuthLogin: vi.fn(() => Promise.resolve()),
  submitClaudeAuthCode: vi.fn(() => Promise.resolve()),
  cancelClaudeAuthLogin: vi.fn(() => Promise.resolve()),
}));

const eventMocks = vi.hoisted(() => ({
  listeners: new Map<string, Array<(event: { payload: unknown }) => void>>(),
  emit(event: string, payload: unknown) {
    for (const listener of this.listeners.get(event) ?? []) {
      listener({ payload });
    }
  },
  reset() {
    this.listeners.clear();
  },
}));

vi.mock("../../../stores/useAppStore", () => {
  const useAppStore = <T,>(selector: (state: typeof appStore) => T): T =>
    selector(appStore);
  useAppStore.getState = () => appStore;
  return { useAppStore };
});

vi.mock("../../../services/tauri", () => serviceMocks);

vi.mock("../../auth/ClaudeAccountsSetting", () => ({
  ClaudeAccountsSetting: () => null,
}));

vi.mock("../../auth/ClaudeModelAccessStatus", () => ({
  ClaudeModelAccessStatus: () => null,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((event: string, callback: (event: { payload: unknown }) => void) => {
    const listeners = eventMocks.listeners.get(event) ?? [];
    listeners.push(callback);
    eventMocks.listeners.set(event, listeners);
    return Promise.resolve(() => {
      const current = eventMocks.listeners.get(event) ?? [];
      eventMocks.listeners.set(
        event,
        current.filter((listener) => listener !== callback),
      );
    });
  }),
}));

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string) => key,
  }),
}));

import { ModelSettings } from "./ModelSettings";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

function backend(overrides: Partial<AgentBackendConfig>): AgentBackendConfig {
  return {
    id: "anthropic",
    label: "Claude Code",
    kind: "anthropic",
    base_url: null,
    enabled: true,
    default_model: "opus",
    manual_models: [],
    discovered_models: [],
    auth_ref: null,
    capabilities,
    context_window_default: 200_000,
    model_discovery: false,
    has_secret: false,
    ...overrides,
  };
}

async function renderModelSettings(): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<ModelSettings />);
  });
  return container;
}

describe("ModelSettings", () => {
  beforeEach(() => {
    appStore.alternativeBackendsEnabled = true;
    appStore.alternativeBackendsAvailable = true;
    appStore.codexEnabled = true;
    appStore.antigravityEnabled = true;
    appStore.agentBackends = [];
    appStore.settingsFocus = null;
    appStore.claudeAuthFailure = null;
    for (const value of Object.values(appStore)) {
      if (typeof value === "function" && "mockClear" in value) {
        value.mockClear();
      }
    }
    eventMocks.reset();
    serviceMocks.getAppSetting.mockReset();
    serviceMocks.getAppSetting.mockResolvedValue(null);
    serviceMocks.setAppSetting.mockClear();
    serviceMocks.deleteAppSetting.mockClear();
    serviceMocks.listAppSettingsWithPrefix.mockClear();
    serviceMocks.listAgentBackends.mockReset();
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [
        backend({ id: "anthropic", label: "Claude Code", kind: "anthropic" }),
        backend({
          id: "codex",
          label: "Codex",
          kind: "codex_native",
          default_model: "gpt-5.4",
        }),
      ],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.getClaudeAuthStatus.mockReset();
    serviceMocks.getClaudeAuthStatus.mockResolvedValue({
      state: "signed_out",
      loggedIn: false,
      verified: false,
      authMethod: null,
      apiProvider: null,
      message: null,
    });
    serviceMocks.claudeAuthLogin.mockClear();
    serviceMocks.submitClaudeAuthCode.mockClear();
    serviceMocks.cancelClaudeAuthLogin.mockClear();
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

  it("offers Grok CLI discovery without endpoint, credential or custom command fields", async () => {
    const grok = backend({
      id: "grok", label: "Grok Build", kind: "grok", enabled: false,
      default_model: "default", model_discovery: true,
    });
    appStore.agentBackends = [grok];
    serviceMocks.listAgentBackends.mockResolvedValueOnce({
      backends: [grok], default_backend_id: "anthropic", warnings: [],
    });
    const container = await renderModelSettings();
    expect(container.textContent).toContain("Grok Build");
    expect(container.textContent).toContain("models_backend_grok_setup");
    expect(container.textContent).toContain("models_backend_refresh");
    expect(container.textContent).not.toContain("models_backend_base_url");
    expect(container.textContent).not.toContain("models_backend_secret");
    expect(container.textContent).not.toContain("models_acp_remove");
    expect(container.textContent).not.toContain("models_acp_command_label");
    const button = [...container.querySelectorAll("button")].find(
      (item) => item.textContent === "models_backend_test",
    );
    expect(button).toBeDefined();
    await act(async () => { button?.click(); });
    expect(serviceMocks.testAgentBackend).toHaveBeenCalledWith("grok");
  });

  it("lists the Antigravity card on its own switch while Agent providers is off", async () => {
    appStore.alternativeBackendsEnabled = false;
    appStore.codexEnabled = false;
    const agy = backend({ id: "antigravity", label: "Antigravity", kind: "antigravity" });
    const ollama = backend({ id: "ollama", label: "Ollama", kind: "ollama" });
    appStore.agentBackends = [agy, ollama];
    serviceMocks.listAgentBackends.mockResolvedValueOnce({
      backends: [agy, ollama],
      default_backend_id: "anthropic",
      warnings: [],
    });

    const container = await renderModelSettings();

    expect(container.textContent).toContain("Antigravity");
    expect(container.textContent).not.toContain("Ollama");
  });

  it("turning the Antigravity switch off persists it and records the auto-detect opt-out", async () => {
    const container = await renderModelSettings();
    const toggle = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="models_antigravity_aria"]',
    );
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-checked")).toBe("true");

    await act(async () => {
      toggle?.click();
    });

    expect(appStore.setAntigravityEnabled).toHaveBeenCalledWith(false);
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith("antigravity_enabled", "false");
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
      "agent_backend_auto_detect_disabled:antigravity",
      "true",
    );
    // Agent providers is a separate switch and stays as it was.
    expect(serviceMocks.setAppSetting).not.toHaveBeenCalledWith(
      "alternative_backends_enabled",
      expect.anything(),
    );
    // The opt-out is written before the switch itself.
    const keys = serviceMocks.setAppSetting.mock.calls.map((call: unknown[]) => call[0]);
    expect(keys.indexOf("agent_backend_auto_detect_disabled:antigravity")).toBeLessThan(
      keys.indexOf("antigravity_enabled"),
    );
  });

  it("turning the Antigravity switch on persists it and clears the auto-detect opt-out", async () => {
    appStore.antigravityEnabled = false;
    const container = await renderModelSettings();
    const toggle = container.querySelector<HTMLElement>(
      '[role="switch"][aria-label="models_antigravity_aria"]',
    );
    expect(toggle?.getAttribute("aria-checked")).toBe("false");

    await act(async () => {
      toggle?.click();
    });

    expect(appStore.setAntigravityEnabled).toHaveBeenCalledWith(true);
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith("antigravity_enabled", "true");
    expect(serviceMocks.deleteAppSetting).toHaveBeenCalledWith(
      "agent_backend_auto_detect_disabled:antigravity",
    );
  });

  it("checks Claude Code auth status from the Models provider section", async () => {
    serviceMocks.getClaudeAuthStatus.mockResolvedValue({
      state: "signed_in",
      loggedIn: true,
      verified: false,
      authMethod: "oauth_token",
      apiProvider: "firstParty",
      message: null,
    });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
    });

    expect(serviceMocks.getClaudeAuthStatus).toHaveBeenCalledTimes(1);
    expect(container.textContent).toContain("models_backends_title");
    expect(container.textContent).toContain("auth_setting_label");
    expect(container.textContent).toContain("auth_status_signed_in");
  });

  it("shows default plan mode for Claude-compatible defaults", async () => {
    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(
      container.querySelector('button[aria-label="models_default_plan_mode"]'),
    ).not.toBeNull();
  });

  it("shows default plan mode when the selected default backend is Codex", async () => {
    serviceMocks.getAppSetting.mockImplementation((key: string) => {
      if (key === "default_model") return Promise.resolve("gpt-5.4");
      if (key === "default_agent_backend") return Promise.resolve("codex");
      if (key === "default_plan_mode") return Promise.resolve("true");
      return Promise.resolve(null);
    });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(
      container.querySelector('button[aria-label="models_default_plan_mode"]'),
    ).not.toBeNull();
  });

  it("gives the OpenAI API card a model checklist that saves what is unchecked", async () => {
    const openai = backend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      base_url: "https://example.com/v1",
      default_model: "claude-sonnet-4-5",
      model_discovery: true,
      discovered_models: ["claude-sonnet-4-5", "deepseek-chat", "grok-4"].map((id) => ({
        id,
        label: id,
        context_window_tokens: 128_000,
        discovered: true,
      })),
    });
    appStore.agentBackends = [openai];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [openai],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.saveAgentBackend.mockClear();

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const boxes = Array.from(
      container.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
    );
    expect(boxes.map((box) => box.checked)).toEqual([true, true, true]);
    // The checklist replaces the read-only chips and the comma-separated
    // manual-models field on this card.
    expect(container.textContent).not.toContain("models_backend_discovered_models");
    expect(container.textContent).not.toContain("models_backend_manual_models");
    expect(container.textContent).toContain("models_backend_list_add");
    // The API key field is still there.
    expect(container.querySelector('input[type="password"]')).not.toBeNull();

    await act(async () => {
      boxes[2].click();
    });
    expect(boxes[2].checked).toBe(false);
    expect(boxes[0].checked && boxes[1].checked).toBe(true);
    // The card autosaves its draft on a short debounce.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 600));
    });
    expect(serviceMocks.saveAgentBackend).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "openai-api", hidden_models: ["grok-4"] }),
    );
  });

  it("offers a protocol choice for a compatible endpoint and saves an override", async () => {
    const openai = backend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      base_url: "https://example.com/v1",
      default_model: null,
      model_discovery: true,
      detected_api_protocol: "anthropic_messages",
    });
    appStore.agentBackends = [openai];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [openai],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.saveAgentBackend.mockClear();

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const select = Array.from(container.querySelectorAll("select")).find((candidate) =>
      Array.from(candidate.options).some((option) => option.value === "anthropic_messages"),
    ) as HTMLSelectElement;
    expect(select, "protocol select is rendered").toBeDefined();
    // Auto-detect is the default, and names what was detected.
    expect(select.value).toBe("");
    expect(select.options[0].textContent).toBe("models_backend_protocol_auto_detected");
    expect(Array.from(select.options).map((option) => option.value)).toEqual([
      "",
      "anthropic_messages",
      "openai_responses",
    ]);

    // The card is headed "API endpoints". The endpoint's name is its tab
    // (renamable in place), and the summary line leads with the protocol
    // in place of the raw kind.
    expect(container.textContent).toContain("models_backend_api_endpoints");
    expect(container.textContent).toContain("models_backend_protocol_anthropic · ");
    expect(container.textContent).not.toContain("openai_api · ");
    const title = container.querySelector<HTMLButtonElement>(
      'button[title="models_backend_rename"]',
    );
    expect(title?.textContent).toBe("OpenAI API");

    await act(async () => {
      select.value = "openai_responses";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 600));
    });
    expect(serviceMocks.saveAgentBackend).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "openai-api", api_protocol: "openai_responses" }),
    );

    // Renaming from the title saves the new name with the card.
    await act(async () => {
      title?.click();
    });
    const nameInput = container.querySelector<HTMLInputElement>(
      'input[aria-label="models_backend_rename"]',
    ) as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
        nameInput,
        "Work gateway",
      );
      nameInput.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      nameInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 600));
    });
    expect(serviceMocks.saveAgentBackend).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "openai-api", label: "Work gateway" }),
    );
  });

  it("keeps the protocol field for OpenAI's own API, fixed to Responses, and off other cards", async () => {
    const openai = backend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      base_url: "https://api.openai.com",
      default_model: null,
      model_discovery: true,
      // Left over from when the card pointed at another endpoint.
      api_protocol: "anthropic_messages",
    });
    const ollama = backend({
      id: "ollama",
      label: "Ollama",
      kind: "ollama",
      base_url: "http://localhost:11434",
      default_model: null,
      model_discovery: true,
    });
    appStore.agentBackends = [openai, ollama];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [openai, ollama],
      default_backend_id: "anthropic",
      warnings: [],
    });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // The field is always on the card, so the form never reflows while a
    // Base URL is typed. For OpenAI's own API it is fixed: disabled, on
    // auto, and not showing the stale choice as if it applied.
    const protocolSelects = Array.from(container.querySelectorAll("select")).filter(
      (candidate) =>
        Array.from(candidate.options).some((option) => option.value === "anthropic_messages"),
    );
    expect(protocolSelects).toHaveLength(1);
    expect(protocolSelects[0].disabled).toBe(true);
    expect(protocolSelects[0].value).toBe("");
    expect(protocolSelects[0].options[0].textContent).toBe(
      "models_backend_protocol_auto_detected",
    );
    expect(container.textContent).toContain("models_backend_protocol_openai · ");
    // OpenAI's own API is an endpoint like any other: same heading, with
    // "OpenAI API" as its name. Exactly one card (not Ollama's) gets it.
    expect(container.textContent).toContain("models_backend_api_endpoints");
    const names = container.querySelectorAll('button[title="models_backend_rename"]');
    expect(names).toHaveLength(1);
    expect(names[0].textContent).toBe("OpenAI API");
    expect(container.textContent).not.toContain("openai_api · ");
    // Other cards keep their own title and kind line.
    expect(container.textContent).toContain("Ollama");
    expect(container.textContent).toContain("ollama · ");
  });

  it("lets the protocol be picked before a Base URL is entered", async () => {
    const openai = backend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      base_url: null,
      default_model: null,
      model_discovery: true,
    });
    appStore.agentBackends = [openai];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [openai],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.saveAgentBackend.mockClear();

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const select = Array.from(container.querySelectorAll("select")).find((candidate) =>
      Array.from(candidate.options).some((option) => option.value === "anthropic_messages"),
    ) as HTMLSelectElement;
    expect(select.disabled).toBe(false);
    // Nothing has been detected for a card with no endpoint yet.
    expect(select.options[0].textContent).toBe("models_backend_protocol_auto");
    // The empty field names the default it falls back to.
    expect(
      container.querySelector('input[placeholder="https://api.openai.com"]'),
    ).not.toBeNull();

    await act(async () => {
      select.value = "anthropic_messages";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 600));
    });
    expect(serviceMocks.saveAgentBackend).toHaveBeenLastCalledWith(
      expect.objectContaining({ id: "openai-api", api_protocol: "anthropic_messages" }),
    );
  });

  it("keeps every API endpoint in one card, as tabs, with Remove on added ones", async () => {
    const builtin = backend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      base_url: "https://api.openai.com",
      enabled: false,
      default_model: null,
      model_discovery: true,
    });
    const codex = backend({ id: "codex", label: "Codex", kind: "codex_native" });
    const added = backend({
      id: "endpoint-example-com",
      label: "example.com",
      kind: "openai_api",
      base_url: "https://example.com/v1",
      enabled: true,
      default_model: null,
      model_discovery: true,
      detected_api_protocol: "anthropic_messages",
    });
    appStore.agentBackends = [builtin, codex, added];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [builtin, codex, added],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.deleteAgentBackend.mockClear();
    serviceMocks.deleteAgentBackend.mockResolvedValue([builtin, codex]);

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    // One card for both endpoints: its heading appears once, with a tab each.
    const text = () => container.textContent ?? "";
    expect(text().split("models_backend_api_endpoints").length - 1).toBe(1);
    const tabs = () => Array.from(container.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
    expect(tabs().map((tab) => tab.textContent)).toEqual(["OpenAI API", "example.com"]);
    // Only the selected endpoint's settings are drawn. It opens on the one
    // that is switched on, and an added endpoint can be removed.
    const baseUrls = () =>
      Array.from(container.querySelectorAll<HTMLInputElement>("input"))
        .map((input) => input.value)
        .filter((value) => value.startsWith("https://"));
    expect(baseUrls()).toEqual(["https://example.com/v1"]);
    const removeButtons = () =>
      Array.from(container.querySelectorAll("button")).filter(
        (candidate) => candidate.textContent === "models_acp_remove",
      );
    expect(removeButtons()).toHaveLength(1);
    // The plus for another endpoint is part of the card.
    expect(
      container.querySelector('button[aria-label="models_endpoint_add_button"]'),
    ).not.toBeNull();

    // The built-in endpoint's tab shows its settings, with no Remove.
    await act(async () => {
      tabs()[0].click();
    });
    expect(baseUrls()).toEqual(["https://api.openai.com"]);
    expect(removeButtons()).toHaveLength(0);

    // Back on the added endpoint, Remove deletes that endpoint.
    await act(async () => {
      tabs()[1].click();
    });
    await act(async () => {
      removeButtons()[0].click();
      await Promise.resolve();
    });
    expect(serviceMocks.deleteAgentBackend).toHaveBeenCalledWith("endpoint-example-com");
  });

  it("shows a failed test as an error on the card", async () => {
    const openai = backend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      base_url: "https://example.com/v1",
      default_model: null,
      model_discovery: true,
    });
    appStore.agentBackends = [openai];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [openai],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.saveAgentBackend.mockResolvedValue([openai]);
    serviceMocks.testAgentBackend.mockResolvedValueOnce({
      ok: false,
      message: "OpenAI API rejected the API key. Check the key and test again.",
      backends: [openai],
    });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const testButton = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "models_backend_test",
    ) as HTMLButtonElement;
    await act(async () => {
      testButton.click();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 50));
    });

    const alert = container.querySelector('[role="alert"]');
    expect(alert?.textContent).toContain("rejected the API key");
  });

  it("leaves other discovery cards' model chips as plain labels", async () => {
    const ollama = backend({
      id: "ollama",
      label: "Ollama",
      kind: "ollama",
      default_model: null,
      model_discovery: true,
      discovered_models: [
        { id: "qwen3-coder", label: "qwen3-coder", context_window_tokens: 64_000, discovered: true },
      ],
    });
    appStore.agentBackends = [ollama];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [ollama],
      default_backend_id: "anthropic",
      warnings: [],
    });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(container.textContent).toContain("models_backend_discovered_models");
    expect(container.textContent).toContain("qwen3-coder");
    expect(container.querySelectorAll('input[type="checkbox"]')).toHaveLength(0);
    expect(container.textContent).not.toContain("models_backend_list_add");
    expect(container.querySelector('input[type="password"]')).not.toBeNull();
  });

  it("honors the Claude auth focus target from the Models provider section", async () => {
    appStore.settingsFocus = "claude-auth";
    await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
    });

    expect(appStore.clearSettingsFocus).toHaveBeenCalledTimes(1);
  });

  it("keeps the Claude Code browser-code sign-in flow working from Models", async () => {
    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
    });

    const signIn = Array.from(container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("auth_sign_in"),
    );
    expect(signIn).not.toBeUndefined();
    await act(async () => {
      signIn?.click();
      await Promise.resolve();
    });
    await act(async () => {
      eventMocks.emit("auth://login-progress", {
        stream: "stdout",
        line: "If the browser didn't open, visit: https://claude.ai/auth/code",
      });
      await Promise.resolve();
    });

    const codeInput = container.querySelector<HTMLInputElement>(
      'input[placeholder="auth_code_placeholder"]',
    );
    expect(codeInput).not.toBeNull();
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(
        codeInput,
        "  abc-123  ",
      );
      codeInput!.dispatchEvent(new Event("input", { bubbles: true }));
      await Promise.resolve();
    });
    const submit = Array.from(container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("auth_submit_code"),
    );
    expect(submit?.disabled).toBe(false);
    await act(async () => {
      submit?.click();
      await Promise.resolve();
    });

    expect(serviceMocks.claudeAuthLogin).toHaveBeenCalledTimes(1);
    expect(serviceMocks.submitClaudeAuthCode).toHaveBeenCalledWith("abc-123");
  });

  it("surfaces chat auth failures in the Models Claude Code provider row", async () => {
    appStore.claudeAuthFailure = {
      messageId: "assistant-1",
      error: "Failed to authenticate. API Error: 401 Invalid authentication credentials",
    };
    serviceMocks.getClaudeAuthStatus.mockResolvedValue({
      state: "signed_in",
      loggedIn: true,
      verified: false,
      authMethod: "oauth_token",
      apiProvider: "firstParty",
      message: null,
    });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
    });

    expect(container.textContent).toContain("auth_status_last_failure");
    expect(container.textContent).toContain(
      "Invalid authentication credentials (401)",
    );
    expect(container.textContent).not.toContain("auth_status_signed_in");
  });

  it("does not persist unknown auth validation results as chat auth failures", async () => {
    serviceMocks.getClaudeAuthStatus
      .mockResolvedValueOnce({
        state: "signed_in",
        loggedIn: true,
        verified: false,
        authMethod: "oauth_token",
        apiProvider: "firstParty",
        message: null,
      })
      .mockResolvedValueOnce({
        state: "unknown",
        loggedIn: true,
        verified: false,
        authMethod: "oauth_token",
        apiProvider: "firstParty",
        message: "Claude Code auth validation timed out.",
      });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
    });

    const refresh = container.querySelector<HTMLButtonElement>(
      'button[aria-label="auth_refresh_status"]',
    );
    expect(refresh).not.toBeNull();
    await act(async () => {
      refresh?.click();
      await Promise.resolve();
    });

    expect(serviceMocks.getClaudeAuthStatus).toHaveBeenCalledTimes(2);
    expect(serviceMocks.getClaudeAuthStatus).toHaveBeenLastCalledWith(true);
    expect(appStore.setClaudeAuthFailure).not.toHaveBeenCalled();
  });

  it("does not resolve a chat auth failure until sign-in validates", async () => {
    appStore.claudeAuthFailure = {
      messageId: "assistant-1",
      error: "Not logged in · Please run /login",
    };
    serviceMocks.getClaudeAuthStatus
      .mockResolvedValueOnce({
        state: "signed_in",
        loggedIn: true,
        verified: false,
        authMethod: "oauth_token",
        apiProvider: "firstParty",
        message: null,
      })
      .mockResolvedValueOnce({
        state: "signed_out",
        loggedIn: false,
        verified: false,
        authMethod: null,
        apiProvider: null,
        message: "Not logged in · Please run /login",
      });

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
    });

    const signIn = Array.from(container.querySelectorAll("button")).find((button) =>
      button.textContent?.includes("auth_reauthenticate"),
    );
    expect(signIn).not.toBeUndefined();
    await act(async () => {
      signIn?.click();
      await Promise.resolve();
    });
    await act(async () => {
      eventMocks.emit("auth://login-complete", { success: true, error: null });
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(serviceMocks.getClaudeAuthStatus).toHaveBeenLastCalledWith(true);
    expect(appStore.setResolvedClaudeAuthFailureMessageId).not.toHaveBeenCalledWith(
      "assistant-1",
    );
    expect(appStore.setResolvedClaudeAuthFailureMessageId).toHaveBeenCalledWith(null);
    expect(appStore.setClaudeAuthFailure).toHaveBeenCalledWith({
      messageId: "assistant-1",
      error: "Not logged in · Please run /login",
    });
  });

  it("lets each model group configure its workspace naming model independently", async () => {
    const anthropic = backend({
      id: "anthropic",
      label: "Claude Code",
      kind: "anthropic",
      default_model: "opus",
      model_discovery: false,
    });
    const antigravity = backend({
      id: "antigravity",
      label: "Antigravity",
      kind: "antigravity",
      default_model: "gemini-4-neon",
      model_discovery: true,
      discovered_models: [
        { id: "gemini-4-neon", label: "Gemini 4 Neon", context_window_tokens: 1_048_576, discovered: true },
        { id: "gemini-4-carbon", label: "Gemini 4 Carbon", context_window_tokens: 1_048_576, discovered: true },
      ],
    });
    appStore.antigravityEnabled = true;
    appStore.agentBackends = [anthropic, antigravity];
    serviceMocks.listAgentBackends.mockResolvedValue({
      backends: [anthropic, antigravity],
      default_backend_id: "anthropic",
      warnings: [],
    });
    serviceMocks.listAppSettingsWithPrefix.mockImplementation((prefix: string) =>
      Promise.resolve(
        prefix === "workspace_naming_model:"
          ? [["workspace_naming_model:antigravity", "gemini-4-carbon"]]
          : [],
      ),
    );

    const container = await renderModelSettings();
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });

    const claudeTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-labelledby="anthropic-naming-model-label"]',
    );
    const agyTrigger = container.querySelector<HTMLButtonElement>(
      'button[aria-labelledby="antigravity-naming-model-label"]',
    );
    expect(claudeTrigger).not.toBeNull();
    expect(agyTrigger).not.toBeNull();
    expect(agyTrigger?.textContent).toContain("Gemini 4 Carbon");

    // Pick Sonnet for Claude Code naming.
    await act(async () => {
      claudeTrigger?.click();
      await Promise.resolve();
    });
    const sonnetOption = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="option"]')).find(
      (opt) => opt.textContent?.includes("Sonnet 5.6"),
    );
    expect(sonnetOption).not.toBeUndefined();
    await act(async () => {
      sonnetOption?.click();
      await Promise.resolve();
    });
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
      "workspace_naming_model:anthropic",
      "sonnet",
    );

    // Reset Antigravity back to Auto -> deletes the setting key.
    await act(async () => {
      agyTrigger?.click();
      await Promise.resolve();
    });
    const autoOption = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="option"]')).find(
      (opt) => opt.textContent?.includes("models_backend_naming_model_auto_model"),
    );
    expect(autoOption).not.toBeUndefined();
    await act(async () => {
      autoOption?.click();
      await Promise.resolve();
    });
    expect(serviceMocks.deleteAppSetting).toHaveBeenCalledWith(
      "workspace_naming_model:antigravity",
    );
  });
});
