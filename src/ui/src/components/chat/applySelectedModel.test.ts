// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentBackendConfig } from "../../services/tauri";

const appStore = vi.hoisted(() => ({
  selectedModel: {} as Record<string, string>,
  selectedModelProvider: {} as Record<string, string>,
  setSelectedModel: vi.fn((sid: string, model: string, provider?: string) => {
    appStore.selectedModel[sid] = model;
    if (provider) appStore.selectedModelProvider[sid] = provider;
  }),
  disable1mContext: false,
  fastMode: {} as Record<string, boolean>,
  setFastMode: vi.fn((sid: string, v: boolean) => {
    appStore.fastMode[sid] = v;
  }),
  effortLevel: {} as Record<string, string>,
  setEffortLevel: vi.fn((sid: string, v: string) => {
    appStore.effortLevel[sid] = v;
  }),
  clearAgentQuestion: vi.fn(),
  clearPlanApproval: vi.fn(),
  clearAgentApproval: vi.fn(),
  claudeAuthMethod: null as string | null,
  alternativeBackendsEnabled: true,
  agentBackends: [] as AgentBackendConfig[],
  codexEnabled: true,
  pushToast: vi.fn(),
  addToast: vi.fn(),
  daybreak: {} as Record<string, boolean | null>,
  codexDaybreakDefault: null as boolean | null,
  setDaybreak: vi.fn((sid: string, v: boolean | null) => {
    appStore.daybreak[sid] = v;
  }),
}));

const serviceMocks = vi.hoisted(() => ({
  resetAgentSession: vi.fn(() => Promise.resolve()),
  setAppSetting: vi.fn(() => Promise.resolve()),
  prepareCrossHarnessMigration: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../stores/useAppStore", () => {
  const useAppStore = <T,>(selector: (state: typeof appStore) => T): T =>
    selector(appStore);
  useAppStore.getState = () => appStore;
  return { useAppStore };
});

vi.mock("../../services/tauri", () => serviceMocks);

// applySelectedModel is imported AFTER the mocks so its module-scope
// `import` of useAppStore + services/tauri picks up the stubs.
const { applySelectedModel } = await import("./applySelectedModel");

function backend(
  id: string,
  kind: AgentBackendConfig["kind"],
  models: { id: string; label?: string; ctx?: number }[] = [],
  overrides: Partial<AgentBackendConfig> = {},
): AgentBackendConfig {
  return {
    id,
    label: id,
    kind,
    enabled: true,
    base_url: "",
    default_model: null,
    model_discovery: "manual",
    manual_models: models.map((m) => ({
      id: m.id,
      label: m.label ?? m.id,
      context_window_tokens: m.ctx ?? 200_000,
    })),
    discovered_models: [],
    capabilities: { thinking: false, effort: false, fast_mode: false },
    runtime_harness: null,
    ...overrides,
  } as unknown as AgentBackendConfig;
}

function resetState() {
  appStore.selectedModel = {};
  appStore.selectedModelProvider = {};
  appStore.disable1mContext = false;
  appStore.fastMode = {};
  appStore.effortLevel = {};
  appStore.claudeAuthMethod = null;
  appStore.alternativeBackendsEnabled = true;
  appStore.agentBackends = [];
  appStore.codexEnabled = true;
  appStore.setSelectedModel.mockClear();
  appStore.setFastMode.mockClear();
  appStore.setEffortLevel.mockClear();
  appStore.clearAgentQuestion.mockClear();
  appStore.clearPlanApproval.mockClear();
  appStore.clearAgentApproval.mockClear();
  appStore.pushToast.mockClear();
  appStore.addToast.mockClear();
  appStore.daybreak = {};
  appStore.codexDaybreakDefault = null;
  appStore.setDaybreak.mockClear();
  serviceMocks.resetAgentSession.mockClear();
  serviceMocks.setAppSetting.mockClear();
  serviceMocks.prepareCrossHarnessMigration.mockClear();
  serviceMocks.prepareCrossHarnessMigration.mockImplementation(() => Promise.resolve());
}

beforeEach(() => resetState());
afterEach(() => resetState());

describe("applySelectedModel", () => {
  describe("same-harness model swap", () => {
    it("does NOT call resetAgentSession when switching Sonnet 4.6 -> Opus 4.7 (both Claude Code)", async () => {
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "claude-opus-4-7", "anthropic");

      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
      expect(appStore.setSelectedModel).toHaveBeenCalledWith(
        "sess-1",
        "claude-opus-4-7",
        "anthropic",
      );
      expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
        "model:sess-1",
        "claude-opus-4-7",
      );
      expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
        "model_provider:sess-1",
        "anthropic",
      );
    });

    it("does NOT call resetAgentSession swapping between Codex-native sibling models", async () => {
      appStore.agentBackends = [
        backend("codex-native", "codex_native", [
          { id: "gpt-5.4", label: "gpt-5.4" },
          { id: "gpt-5.5", label: "gpt-5.5" },
        ]),
      ];
      appStore.selectedModel["sess-1"] = "gpt-5.4";
      appStore.selectedModelProvider["sess-1"] = "codex-native";

      await applySelectedModel("sess-1", "gpt-5.5", "codex-native");

      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("does NOT call resetAgentSession when the swap is a no-op (same model + provider)", async () => {
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "sonnet", "anthropic");

      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });
  });

  describe("cross-harness model swap", () => {
    it("migrates across ACP providers and preserves the session between Grok models", async () => {
      appStore.agentBackends = [
        backend("acp-other", "custom_acp", [{ id: "other" }]),
        backend("grok", "grok", [{ id: "default" }, { id: "grok-4.7" }]),
      ];
      appStore.selectedModel["sess-1"] = "other";
      appStore.selectedModelProvider["sess-1"] = "acp-other";
      await applySelectedModel("sess-1", "default", "grok");
      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledWith("sess-1");
      await applySelectedModel("sess-1", "grok-4.7", "grok");
      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledTimes(1);
      await applySelectedModel("sess-1", "other", "acp-other");
      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledTimes(2);
    });

    it("prepares cross-harness migration when crossing from Claude Code -> Codex app server", async () => {
      appStore.agentBackends = [
        backend("codex-native", "codex_native", [
          { id: "gpt-5.4", label: "gpt-5.4" },
        ]),
      ];
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "gpt-5.4", "codex-native");

      // Migration takes precedence: it preserves the prior conversation
      // as a synthetic prelude on the new harness, instead of wiping.
      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledWith("sess-1");
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("prepares cross-harness migration when crossing from Claude Code -> Codex app server (single manual model)", async () => {
      appStore.agentBackends = [
        backend("codex-native", "codex_native", [
          { id: "gpt-5.5", label: "gpt-5.5" },
        ]),
      ];
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "gpt-5.5", "codex-native");

      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledWith("sess-1");
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("prepares cross-harness migration when the prior model has been removed from the registry (unknown-prev defensive path)", async () => {
      // Regression: if the previously-selected model/provider is no
      // longer in the registry (backend disabled, removed from
      // manifest, OAuth-gated entry hidden), `prevHarness` resolves
      // to `undefined`. Previously this skipped the migration even
      // though the runtime harness was almost certainly changing —
      // the next turn would `--resume` the prior `session_id` under
      // a new harness that can't read its transcript, and silently
      // restart with no context. Treat unknown-prev-with-prior-
      // selection as "assume harness changed" and route through
      // migration so the prelude preserves context defensively.
      appStore.agentBackends = [
        backend("codex-native", "codex_native", [
          { id: "gpt-5.5", label: "gpt-5.5" },
        ]),
      ];
      // Prior selection is on a backend NOT in the current registry
      // (`anthropic` is absent from agentBackends here).
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "gpt-5.5", "codex-native");

      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledWith("sess-1");
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("falls back to resetAgentSession when prepareCrossHarnessMigration throws", async () => {
      // The Rust command can fail (missing chat session row, DB
      // error). When that happens, the next-best behaviour is a
      // hard reset — strictly better than leaving the session in
      // an inconsistent state where the harness changed but the
      // prior session_id is still on the row.
      serviceMocks.prepareCrossHarnessMigration.mockImplementationOnce(() =>
        Promise.reject(new Error("Chat session not found")),
      );
      appStore.agentBackends = [
        backend("codex-native", "codex_native", [
          { id: "gpt-5.4", label: "gpt-5.4" },
        ]),
      ];
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "gpt-5.4", "codex-native");

      expect(serviceMocks.prepareCrossHarnessMigration).toHaveBeenCalledWith("sess-1");
      expect(serviceMocks.resetAgentSession).toHaveBeenCalledWith("sess-1");
    });
  });

  describe("first-time selection (no previous model)", () => {
    it("does NOT call resetAgentSession when there is no prior selection", async () => {
      // Empty store: no prior selection means no transcript to lose.
      await applySelectedModel("sess-1", "claude-opus-4-7", "anthropic");
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });
  });

  describe("1M-context fallback", () => {
    it("substitutes the non-1M fallback when disable1mContext is true (still same-harness, no reset)", async () => {
      appStore.disable1mContext = true;
      appStore.selectedModel["sess-1"] = "claude-opus-4-7";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "claude-opus-4-8[1m]", "anthropic");

      expect(appStore.setSelectedModel).toHaveBeenCalledWith(
        "sess-1",
        "claude-opus-4-8",
        "anthropic",
      );
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("does NOT substitute the `opus` alias (Opus 5.6 is natively 1M, no 200K variant)", async () => {
      appStore.disable1mContext = true;
      appStore.selectedModel["sess-1"] = "claude-opus-4-7";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "opus", "anthropic");

      expect(appStore.setSelectedModel).toHaveBeenCalledWith(
        "sess-1",
        "opus",
        "anthropic",
      );
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("does NOT substitute the demoted Opus 5 id (natively 1M, no 200K variant)", async () => {
      appStore.disable1mContext = true;
      appStore.selectedModel["sess-1"] = "claude-opus-4-7";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "claude-opus-5", "anthropic");

      expect(appStore.setSelectedModel).toHaveBeenCalledWith(
        "sess-1",
        "claude-opus-5",
        "anthropic",
      );
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("does NOT substitute Fable 5.1 (natively 1M, no 200K variant)", async () => {
      appStore.disable1mContext = true;
      appStore.selectedModel["sess-1"] = "claude-fable-5";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "claude-fable-5-1", "anthropic");

      expect(appStore.setSelectedModel).toHaveBeenCalledWith(
        "sess-1",
        "claude-fable-5-1",
        "anthropic",
      );
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });

    it("does NOT substitute Fable 5.2 (natively 1M, no 200K variant)", async () => {
      appStore.disable1mContext = true;
      appStore.selectedModel["sess-1"] = "claude-fable-5";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "claude-fable-5-2", "anthropic");

      expect(appStore.setSelectedModel).toHaveBeenCalledWith(
        "sess-1",
        "claude-fable-5-2",
        "anthropic",
      );
      expect(serviceMocks.resetAgentSession).not.toHaveBeenCalled();
    });
  });

  describe("clears stale per-session UI state on every swap", () => {
    it("clears pending question/plan/approval state regardless of harness", async () => {
      appStore.selectedModel["sess-1"] = "sonnet";
      appStore.selectedModelProvider["sess-1"] = "anthropic";

      await applySelectedModel("sess-1", "claude-opus-4-7", "anthropic");

      expect(appStore.clearAgentQuestion).toHaveBeenCalledWith("sess-1");
      expect(appStore.clearPlanApproval).toHaveBeenCalledWith("sess-1");
      expect(appStore.clearAgentApproval).toHaveBeenCalledWith("sess-1");
    });
  });

  describe("Daybreak", () => {
    const DAYBREAK = { programs: ["standard", "daybreakBlue"], availability: "available" };
    const STANDARD_ONLY = { programs: ["standard"], availability: "unavailableForModel" };

    beforeEach(() => {
      const codex = backend("codex", "codex_native");
      const model = (id: string, cyber_access?: typeof DAYBREAK) => ({
        id,
        label: id.toUpperCase(),
        context_window_tokens: 272_000,
        discovered: true,
        cyber_access,
      });
      codex.discovered_models = [
        model("gpt-6-sol", DAYBREAK),
        model("gpt-6-luna", DAYBREAK),
        model("gpt-6.3-astra", STANDARD_ONLY),
        model("gpt-unknown"),
      ];
      appStore.agentBackends = [codex];
      appStore.selectedModel["sess-1"] = "gpt-6-sol";
      appStore.selectedModelProvider["sess-1"] = "codex";
    });

    it("turns off, saves and says so when the new model doesn't support it", async () => {
      appStore.daybreak["sess-1"] = true;

      await applySelectedModel("sess-1", "gpt-6.3-astra", "codex");

      expect(appStore.daybreak["sess-1"]).toBe(false);
      expect(serviceMocks.setAppSetting).toHaveBeenCalledWith("daybreak:sess-1", "false");
      expect(appStore.addToast).toHaveBeenCalledWith(
        "Daybreak is off for this chat because GPT-6.3-ASTRA doesn't support it.",
      );
    });

    it("also turns off when it was only on through the Codex CLI's preference", async () => {
      appStore.codexDaybreakDefault = true;

      await applySelectedModel("sess-1", "gpt-6.3-astra", "codex");

      expect(serviceMocks.setAppSetting).toHaveBeenCalledWith("daybreak:sess-1", "false");
    });

    it.each([
      ["supports it", "gpt-6-luna", true],
      ["didn't report access", "gpt-unknown", true],
      ["doesn't support it but Daybreak was off", "gpt-6.3-astra", false],
      ["doesn't support it but nothing was chosen", "gpt-6.3-astra", null],
    ])("leaves it alone when the new model %s", async (_name, model, choice) => {
      appStore.daybreak["sess-1"] = choice;

      await applySelectedModel("sess-1", model, "codex");

      expect(appStore.setDaybreak).not.toHaveBeenCalled();
      expect(appStore.addToast).not.toHaveBeenCalled();
    });
  });
});
