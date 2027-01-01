import { describe, it, expect } from "vitest";
import {
  MODELS,
  buildModelRegistry,
  findModelInRegistry,
  findProviderQualifiedModel,
  getHarnessForModel,
  is1mContextModel,
  get1mFallback,
  pickerBackendModels,
  type BackendRegistrySource,
} from "./modelRegistry";

/** Ids whose 1M window is native, so they carry no `[1m]` suffix to key off. */
const NATIVELY_1M_IDS = [
  "opus", "claude-opus-5-5", "claude-opus-5", "sonnet", "claude-sonnet-5-5", "claude-sonnet-5", "haiku",
  "claude-fable-5-2", "claude-fable-5-1",
  "claude-mythos-5-2", "claude-mythos-5-1",
];
const isNatively1m = (id: string) => NATIVELY_1M_IDS.includes(id);

describe("modelRegistry", () => {
  it("every model has a positive integer contextWindowTokens", () => {
    for (const m of MODELS) {
      expect(m.contextWindowTokens, `model ${m.id} is missing contextWindowTokens`).toBeTypeOf("number");
      expect(m.contextWindowTokens, `model ${m.id} has non-positive contextWindowTokens`).toBeGreaterThan(0);
      expect(Number.isInteger(m.contextWindowTokens), `model ${m.id} has non-integer contextWindowTokens`).toBe(true);
    }
  });

  it("1M-context variants report 1_000_000", () => {
    const oneM = MODELS.filter((m) => isNatively1m(m.id) || m.id.endsWith("[1m]"));
    expect(oneM.length).toBeGreaterThan(0);
    for (const m of oneM) {
      expect(m.contextWindowTokens, m.id).toBe(1_000_000);
    }
  });

  it("every natively-1M id is present in the registry", () => {
    for (const id of NATIVELY_1M_IDS) {
      expect(MODELS.find((m) => m.id === id), `${id} missing from MODELS`).toBeDefined();
    }
  });

  it("standard variants report 200_000", () => {
    const standard = MODELS.filter((m) => !isNatively1m(m.id) && !m.id.endsWith("[1m]"));
    expect(standard.length).toBeGreaterThan(0);
    for (const m of standard) {
      expect(m.contextWindowTokens, m.id).toBe(200_000);
    }
  });

  describe("is1mContextModel", () => {
    it("returns true for 1M-context models", () => {
      const oneM = MODELS.filter((m) => m.contextWindowTokens >= 1_000_000);
      expect(oneM.length).toBeGreaterThan(0);
      for (const m of oneM) {
        expect(is1mContextModel(m.id), m.id).toBe(true);
      }
    });

    it("returns false for standard-context models", () => {
      const standard = MODELS.filter((m) => m.contextWindowTokens < 1_000_000);
      expect(standard.length).toBeGreaterThan(0);
      for (const m of standard) {
        expect(is1mContextModel(m.id), m.id).toBe(false);
      }
    });

    it("returns false for unknown model IDs", () => {
      expect(is1mContextModel("unknown-model")).toBe(false);
    });
  });

  describe("get1mFallback", () => {
    it("maps 1M models to their 200K equivalents", () => {
      expect(get1mFallback("claude-fable-5[1m]")).toBe("claude-fable-5");
      // Opus 4.8 1M now falls back to the pinned 200K id, not the `opus`
      // alias (which moved to Opus 5).
      expect(get1mFallback("claude-opus-4-8[1m]")).toBe("claude-opus-4-8");
      expect(get1mFallback("claude-opus-4-7[1m]")).toBe("claude-opus-4-7");
      // Sonnet 4.6 1M now falls back to the pinned 200K id, not the `sonnet`
      // alias (which moved to Sonnet 5).
      expect(get1mFallback("claude-sonnet-4-6[1m]")).toBe("claude-sonnet-4-6");
      expect(get1mFallback("claude-opus-4-6[1m]")).toBe("claude-opus-4-6");
    });

    it("returns the `opus` alias unchanged (Opus 5.6 is natively 1M, no 200K variant)", () => {
      expect(get1mFallback("opus")).toBe("opus");
    });

    it.each(["claude-opus-5-5", "claude-opus-5", "claude-sonnet-5-5", "claude-sonnet-5"])(
      "keeps %s selectable as a native 1M model under More",
      (id) => {
        expect(MODELS.find((m) => m.id === id)).toMatchObject({ legacy: true, extraUsage: false });
        expect(get1mFallback(id)).toBe(id);
      },
    );

    it("labels the nickname rows with the versions Claudette pins them to", () => {
      // Mirrors PINNED_MODEL_ALIASES in src/agent/model_aliases.rs.
      const label = (id: string) => MODELS.find((m) => m.id === id)?.label;
      expect([label("opus"), label("sonnet"), label("haiku")]).toEqual(["Opus 5.6", "Sonnet 5.6", "Haiku 5.5"]);
    });

    it("returns the `sonnet` alias unchanged (Sonnet 5.6 is natively 1M, no 200K variant)", () => {
      expect(get1mFallback("sonnet")).toBe("sonnet");
    });

    it("returns Fable 5.2 / Fable 5.1 unchanged (natively 1M, no 200K variant) but still maps Fable 5 1M", () => {
      expect(get1mFallback("claude-fable-5-2")).toBe("claude-fable-5-2");
      expect(get1mFallback("claude-fable-5-1")).toBe("claude-fable-5-1");
      expect(get1mFallback("claude-fable-5[1m]")).toBe("claude-fable-5");
    });

    it("marks only Mythos as limited access, under More and natively 1M", () => {
      expect(MODELS.filter((m) => m.limitedAccess).map((m) => [m.id, m.label, m.legacy])).toEqual([
        ["claude-mythos-5-2", "Mythos 5.2", true],
        ["claude-mythos-5-1", "Mythos 5.1", true],
      ]);
      expect(get1mFallback("claude-mythos-5-2")).toBe("claude-mythos-5-2");
    });

    it("returns non-1M models unchanged", () => {
      expect(get1mFallback("claude-sonnet-4-6")).toBe("claude-sonnet-4-6");
      expect(get1mFallback("claude-opus-4-7")).toBe("claude-opus-4-7");
      expect(get1mFallback("haiku")).toBe("haiku");
    });

    it("returns unknown model IDs unchanged", () => {
      expect(get1mFallback("unknown-model")).toBe("unknown-model");
    });

    it("every 1M model has a fallback that exists in the registry", () => {
      const oneM = MODELS.filter((m) => m.contextWindowTokens >= 1_000_000);
      for (const m of oneM) {
        const fallback = get1mFallback(m.id);
        const target = MODELS.find((t) => t.id === fallback);
        expect(target, `${m.id} → ${fallback} not in MODELS`).toBeDefined();
        // The fallback is either a strictly-smaller (200K) model, or the model
        // itself when it is natively 1M with no 200K variant (Sonnet 5 — the CLI
        // caps it to 200K under the same id rather than swapping to another model).
        if (fallback !== m.id) {
          expect(target!.contextWindowTokens, `${m.id} → ${fallback} should be non-1M`).toBeLessThan(1_000_000);
        }
      }
    });
  });

  describe("getHarnessForModel", () => {
    it("returns claude_code for curated Claude Code entries that have no runtimeHarness field", () => {
      expect(getHarnessForModel(MODELS, "sonnet", "anthropic")).toBe("claude_code");
      expect(getHarnessForModel(MODELS, "opus", "anthropic")).toBe("claude_code");
      expect(getHarnessForModel(MODELS, "claude-opus-4-7", "anthropic")).toBe("claude_code");
      expect(getHarnessForModel(MODELS, "haiku", "anthropic")).toBe("claude_code");
    });

    it("returns the backend's effective harness for backend-injected entries", () => {
      const registry = buildModelRegistry(true, [
        {
          id: "openai-api",
          label: "OpenAI API",
          kind: "openai_api",
          enabled: true,
          capabilities: { thinking: false, effort: false, fast_mode: false },
          manual_models: [],
          discovered_models: [
            { id: "gpt-5.4", label: "gpt-5.4", context_window_tokens: 272_000 },
          ],
        },
      ]);
      expect(getHarnessForModel(registry, "gpt-5.4", "openai-api")).toBe("claude_code");
    });

    it("returns codex_app_server for native Codex models", () => {
      const registry = buildModelRegistry(false, [
        {
          id: "codex-native",
          label: "Codex Native",
          kind: "codex_native",
          enabled: true,
          capabilities: { thinking: true, effort: true, fast_mode: false },
          manual_models: [],
          discovered_models: [
            { id: "gpt-5.4", label: "gpt-5.4", context_window_tokens: 272_000 },
          ],
        },
      ], /* codexEnabled */ true);
      expect(getHarnessForModel(registry, "gpt-5.4", "codex-native")).toBe("codex_app_server");
    });

    it("returns undefined for unknown models", () => {
      expect(getHarnessForModel(MODELS, "nonexistent-model")).toBeUndefined();
      expect(getHarnessForModel(MODELS, undefined)).toBeUndefined();
    });
  });

  describe("buildModelRegistry", () => {
    it("offers Grok Auto only when enabled and routes discovered models through ACP", () => {
      const grok: BackendRegistrySource = {
        id: "grok", label: "Grok Build", kind: "grok", enabled: true,
        capabilities: { thinking: true, effort: false, fast_mode: false },
        manual_models: [{ id: "default", label: "Auto", context_window_tokens: 200_000 }],
        discovered_models: [],
      };
      expect(buildModelRegistry(false, [grok])).toBe(MODELS);
      expect(buildModelRegistry(true, [{ ...grok, enabled: false }])).toBe(MODELS);
      expect(getHarnessForModel(buildModelRegistry(true, [grok]), "default", "grok")).toBe("acp");
      const registry = buildModelRegistry(true, [{
        ...grok,
        discovered_models: [{ id: "grok-4.7", label: "Grok 4.7", context_window_tokens: 200_000 }],
      }]);
      expect(registry.find((model) => model.providerQualifiedId === "grok/default")).toBeUndefined();
      expect(registry.find((model) => model.providerQualifiedId === "grok/grok-4.7")).toMatchObject({
        runtimeHarness: "acp", providerLabel: "Grok Build", supportsEffort: false, supportsFastMode: false,
      });
    });

    const antigravityBackend: BackendRegistrySource = {
      id: "antigravity",
      label: "Antigravity",
      kind: "antigravity",
      enabled: true,
      capabilities: { thinking: true, effort: true, fast_mode: false },
      manual_models: [
        { id: "gemini-4-neon", label: "Gemini 4 Neon", context_window_tokens: 1_048_576 },
      ],
      discovered_models: [],
    };

    it("exposes Antigravity on its own switch while alternative backends are off", () => {
      const registry = buildModelRegistry(
        false,
        [antigravityBackend],
        /* codexEnabled */ false,
        /* antigravityEnabled */ true,
      );
      expect(
        registry.find((model) => model.providerQualifiedId === "antigravity/gemini-4-neon"),
      ).toBeDefined();
      expect(getHarnessForModel(registry, "gemini-4-neon", "antigravity")).toBe("antigravity_acp");
    });

    it("hides Antigravity when its switch is off, even with alternative backends on", () => {
      const registry = buildModelRegistry(
        true,
        [antigravityBackend],
        /* codexEnabled */ true,
        /* antigravityEnabled */ false,
      );
      expect(registry).toBe(MODELS);
    });

    it("hides backend models when alternative backends are disabled", () => {
      const registry = buildModelRegistry(false, [
        {
          id: "codex-subscription",
          label: "Codex",
          kind: "codex_subscription",
          enabled: true,
          capabilities: {
            thinking: false,
            effort: false,
            fast_mode: false,
          },
          manual_models: [],
          discovered_models: [
            {
              id: "gpt-5.4",
              label: "gpt-5.4",
              context_window_tokens: 272_000,
            },
          ],
        },
      ]);

      expect(registry).toBe(MODELS);
      expect(registry.find((model) => model.providerQualifiedId === "codex-subscription/gpt-5.4")).toBeUndefined();
    });

    it("exposes discovered backend models and prefers them over manual fallbacks", () => {
      // `custom_openai`, not `openai_api`: on the OpenAI API card manual
      // entries are user-entered custom ids that list alongside discovered
      // models (see `pickerBackendModels` below), not fallbacks.
      const registry = buildModelRegistry(true, [
        {
          id: "openai-api",
          label: "OpenAI API",
          kind: "custom_openai",
          enabled: true,
          capabilities: {
            thinking: false,
            effort: false,
            fast_mode: false,
          },
          manual_models: [
            {
              id: "manual-fallback",
              label: "Manual fallback",
              context_window_tokens: 400_000,
            },
          ],
          discovered_models: [
            {
              id: "gpt-5.4",
              label: "gpt-5.4",
              context_window_tokens: 272_000,
            },
            {
              id: "gpt-5.3-codex",
              label: "gpt-5.3-codex",
              context_window_tokens: 272_000,
            },
          ],
        },
      ]);

      expect(registry.find((model) => model.providerQualifiedId === "openai-api/gpt-5.4")).toBeDefined();
      expect(registry.find((model) => model.providerQualifiedId === "openai-api/gpt-5.3-codex")).toBeDefined();
      expect(registry.find((model) => model.providerQualifiedId === "openai-api/manual-fallback")).toBeUndefined();
    });

    it("exposes native Codex models and normalizes stale capability metadata", () => {
      const registry = buildModelRegistry(false, [
        {
          id: "codex",
          label: "Codex",
          kind: "codex_native",
          enabled: true,
          capabilities: {
            thinking: false,
            effort: false,
            fast_mode: false,
          },
          manual_models: [
            {
              id: "gpt-5.4",
              label: "GPT-5.4",
              context_window_tokens: 400_000,
            },
          ],
          discovered_models: [],
        },
      ], true);

      const codex = registry.find((model) => model.providerQualifiedId === "codex/gpt-5.4");
      expect(codex).toBeDefined();
      expect(codex?.group).toBe("Codex");
      expect(codex?.providerLabel).toBe("Codex");
      expect(codex?.supportsThinking).toBe(true);
      expect(codex?.supportsEffort).toBe(true);
      expect(codex?.supportsFastMode).toBe(true);
    });

  });

  describe("runtimeHarness on flat-backend models", () => {
    it("tags Ollama models with the Claude CLI gateway by default", () => {
      // Ollama's `available_harnesses` is now `[claude_code]`, so the
      // implicit default the picker surfaces is the Claude CLI gateway.
      const registry = buildModelRegistry(true, [
        {
          id: "ollama",
          label: "Ollama",
          kind: "ollama",
          enabled: true,
          capabilities: { thinking: false, effort: false, fast_mode: false },
          manual_models: [],
          discovered_models: [
            { id: "llama3", label: "llama3", context_window_tokens: 128_000 },
          ],
        },
      ]);
      const llama = registry.find((m) => m.id === "llama3");
      expect(llama?.runtimeHarness).toBe("claude_code");
      expect(llama?.providerKind).toBe("ollama");
    });

    it("ignores an out-of-bounds runtime override (defense in depth)", () => {
      // Mirror of the Rust `effective_harness_ignores_override_not_in_available_set`
      // test: a persisted value outside the kind's allow-list silently
      // resolves to the default rather than crossing the routing gate.
      // Uses a Custom-Anthropic-shaped row (allow-list is `["claude_code"]`)
      // so the built-in `id === "anthropic"` filter in
      // `shouldExposeBackendModels` doesn't suppress the test fixture.
      const registry = buildModelRegistry(true, [
        {
          id: "claude-proxy",
          label: "Claude Proxy",
          kind: "custom_anthropic",
          enabled: true,
          runtime_harness: "codex_app_server", // not in Custom-Anthropic's allow-list
          capabilities: { thinking: true, effort: false, fast_mode: false },
          manual_models: [],
          discovered_models: [
            {
              id: "claude-test",
              label: "Claude Test",
              context_window_tokens: 200_000,
            },
          ],
        },
      ]);
      const claude = registry.find((m) => m.id === "claude-test");
      expect(claude?.runtimeHarness).toBe("claude_code");
    });
  });

  describe("backend model exposure & ordering", () => {
    it("does not expose legacy Codex through alternative backends", () => {
      const registry = buildModelRegistry(true, [
        {
          id: "codex-subscription",
          label: "Codex",
          kind: "codex_subscription",
          enabled: true,
          capabilities: {
            thinking: false,
            effort: false,
            fast_mode: false,
          },
          manual_models: [],
          discovered_models: [
            {
              id: "gpt-5.4",
              label: "gpt-5.4",
              context_window_tokens: 272_000,
            },
          ],
        },
      ]);

      expect(registry.find((model) => model.providerQualifiedId === "codex-subscription/gpt-5.4")).toBeUndefined();
    });

    it("orders versioned backend models newest first and moves older bands to More", () => {
      const registry = buildModelRegistry(false, [
        {
          id: "codex",
          label: "Codex",
          kind: "codex_native",
          enabled: true,
          capabilities: {
            thinking: true,
            effort: true,
            fast_mode: true,
          },
          manual_models: [],
          discovered_models: [
            {
              id: "gpt-5.4",
              label: "gpt-5.4",
              context_window_tokens: 400_000,
            },
            {
              id: "gpt-5.2",
              label: "gpt-5.2",
              context_window_tokens: 400_000,
            },
            {
              id: "gpt-5.3-codex",
              label: "gpt-5.3-codex",
              context_window_tokens: 400_000,
            },
            {
              id: "gpt-5.5",
              label: "GPT-5.5",
              context_window_tokens: 400_000,
            },
            {
              id: "gpt-5.3-codex-spark",
              label: "GPT-5.3-Codex-Spark",
              context_window_tokens: 400_000,
            },
            {
              id: "gpt-5.4-mini",
              label: "GPT-5.4-Mini",
              context_window_tokens: 400_000,
            },
          ],
        },
      ], true);

      const codexModels = registry.filter(
        (model) => model.providerId === "codex",
      );
      expect(codexModels.map((model) => model.id)).toEqual([
        "gpt-5.5",
        "gpt-5.4",
        "gpt-5.4-mini",
        "gpt-5.3-codex",
        "gpt-5.3-codex-spark",
        "gpt-5.2",
      ]);
      expect(
        codexModels
          .filter((model) => !model.legacy)
          .map((model) => model.id),
      ).toEqual(["gpt-5.5", "gpt-5.4", "gpt-5.4-mini"]);
      expect(
        codexModels
          .filter((model) => model.legacy)
          .map((model) => model.id),
      ).toEqual(["gpt-5.3-codex", "gpt-5.3-codex-spark", "gpt-5.2"]);
    });
  });

  describe("findModelInRegistry", () => {
    it("uses provider when backend model ids overlap", () => {
      const registry = buildModelRegistry(true, [
        {
          id: "openai-api",
          label: "OpenAI API",
          kind: "openai_api",
          enabled: true,
          capabilities: {
            thinking: false,
            effort: false,
            fast_mode: false,
          },
          manual_models: [],
          discovered_models: [
            {
              id: "gpt-5.4",
              label: "gpt-5.4",
              context_window_tokens: 272_000,
            },
          ],
        },
        {
          id: "codex",
          label: "Codex",
          kind: "codex_native",
          enabled: true,
          capabilities: {
            thinking: true,
            effort: false,
            fast_mode: true,
          },
          manual_models: [],
          discovered_models: [
            {
              id: "gpt-5.4",
              label: "gpt-5.4",
              context_window_tokens: 1_000_000,
            },
          ],
        },
      ], true);

      expect(
        findModelInRegistry(registry, "gpt-5.4", "codex")
          ?.contextWindowTokens,
      ).toBe(1_000_000);
      expect(
        findModelInRegistry(registry, "gpt-5.4", "openai-api")
          ?.contextWindowTokens,
      ).toBe(272_000);
    });
  });

  describe("findProviderQualifiedModel", () => {
    const overlapping = () =>
      buildModelRegistry(true, [
        {
          id: "openai-api",
          label: "OpenAI API",
          kind: "openai_api",
          enabled: true,
          capabilities: { thinking: false, effort: false, fast_mode: false },
          manual_models: [],
          discovered_models: [
            { id: "gpt-5.5", label: "gpt-5.5", context_window_tokens: 272_000 },
          ],
        },
        {
          id: "codex-native",
          label: "Codex",
          kind: "codex_native",
          enabled: true,
          capabilities: { thinking: true, effort: true, fast_mode: false },
          manual_models: [],
          discovered_models: [
            { id: "gpt-5.5", label: "gpt-5.5", context_window_tokens: 272_000 },
          ],
        },
      ], true);

    it("resolves each backend's copy of a shared model id", () => {
      const registry = overlapping();
      expect(
        findProviderQualifiedModel(registry, "gpt-5.5", "codex-native")
          ?.providerId,
      ).toBe("codex-native");
      expect(
        findProviderQualifiedModel(registry, "gpt-5.5", "openai-api")
          ?.providerId,
      ).toBe("openai-api");
    });

    it("returns undefined instead of substituting another backend", () => {
      // The lenient lookup falls back across providers so a loosely-typed
      // `/model gpt-5.5` still resolves; callers holding a persisted
      // (model, provider) pair need the opposite, because a substitution
      // can silently change the runtime harness too.
      const registry = buildModelRegistry(true, [
        {
          id: "openai-api",
          label: "OpenAI API",
          kind: "openai_api",
          enabled: true,
          capabilities: { thinking: false, effort: false, fast_mode: false },
          manual_models: [],
          discovered_models: [
            { id: "gpt-5.5", label: "gpt-5.5", context_window_tokens: 272_000 },
          ],
        },
      ], true);

      expect(findModelInRegistry(registry, "gpt-5.5", "codex-native")?.providerId)
        .toBe("openai-api");
      expect(findProviderQualifiedModel(registry, "gpt-5.5", "codex-native"))
        .toBeUndefined();
    });

    it("treats a curated Claude Code model as provider 'anthropic'", () => {
      const registry = buildModelRegistry(false, []);
      expect(findProviderQualifiedModel(registry, "opus", "anthropic")?.id)
        .toBe("opus");
      // Curated entries carry no providerId; null/undefined normalize the
      // same way the pair is persisted.
      expect(findProviderQualifiedModel(registry, "opus", null)?.id).toBe("opus");
      expect(findProviderQualifiedModel(registry, "opus", "ollama"))
        .toBeUndefined();
    });

    it("returns undefined for a missing or blank model id", () => {
      const registry = overlapping();
      expect(findProviderQualifiedModel(registry, null, "codex-native"))
        .toBeUndefined();
      expect(findProviderQualifiedModel(registry, undefined, "codex-native"))
        .toBeUndefined();
    });
  });

  describe("pickerBackendModels", () => {
    const model = (id: string) => ({ id, label: id, context_window_tokens: 128_000 });
    const compatible = (
      overrides: Partial<BackendRegistrySource> = {},
    ): BackendRegistrySource => ({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      enabled: true,
      capabilities: { thinking: false, effort: false, fast_mode: false },
      manual_models: [],
      discovered_models: [
        model("claude-sonnet-4-5"),
        model("deepseek/deepseek-chat"),
        model("gpt-5.5"),
        model("moonshotai/kimi-k2"),
        model("x-ai/grok-4"),
      ],
      ...overrides,
    });
    const ids = (backend: BackendRegistrySource) =>
      pickerBackendModels(backend).map((entry) => entry.id);

    it("lists every discovered model when nothing is unchecked", () => {
      expect(ids(compatible())).toHaveLength(5);
      expect(ids(compatible({ hidden_models: [] }))).toHaveLength(5);
    });

    it("leaves out exactly the unchecked models", () => {
      expect(ids(compatible({ hidden_models: ["gpt-5.5"] }))).toEqual([
        "claude-sonnet-4-5",
        "deepseek/deepseek-chat",
        "moonshotai/kimi-k2",
        "x-ai/grok-4",
      ]);
    });

    it("keeps the card's default model listed even when it is unchecked", () => {
      const everything = compatible().discovered_models.map((entry) => entry.id);
      expect(
        ids(compatible({ hidden_models: everything, default_model: "gpt-5.5" })),
      ).toEqual(["gpt-5.5"]);
      expect(ids(compatible({ hidden_models: everything }))).toEqual([]);
    });

    it("lists a model the endpoint starts reporting later", () => {
      const before = compatible({ hidden_models: ["gpt-5.5"] });
      const after = {
        ...before,
        discovered_models: [...before.discovered_models, model("qwen4-max")],
      };
      expect(ids(after)).toContain("qwen4-max");
    });

    it("lists OpenAI API custom ids alongside discovered models, unless unchecked", () => {
      const manual_models = [model("team-private-model")];
      expect(ids(compatible({ manual_models }))).toEqual([
        "claude-sonnet-4-5",
        "deepseek/deepseek-chat",
        "gpt-5.5",
        "moonshotai/kimi-k2",
        "x-ai/grok-4",
        "team-private-model",
      ]);
      expect(
        ids(compatible({ manual_models, hidden_models: ["team-private-model"] })),
      ).toHaveLength(5);
      // Before any refresh, the custom ids are all there is.
      expect(ids(compatible({ manual_models, discovered_models: [] }))).toEqual([
        "team-private-model",
      ]);
    });

    it("still lets discovery replace the seeded fallbacks of other kinds", () => {
      const seeded = compatible({
        id: "codex",
        kind: "codex_native",
        manual_models: [model("gpt-6.2-sol")],
        discovered_models: [model("gpt-6.2-astra")],
      });
      expect(ids(seeded)).toEqual(["gpt-6.2-astra"]);
      expect(ids({ ...seeded, discovered_models: [] })).toEqual(["gpt-6.2-sol"]);
    });

    it("feeds the registry: unchecked models leave the picker, slash-bearing ids stay addressable", () => {
      const registry = buildModelRegistry(true, [
        compatible({
          manual_models: [model("team-private-model")],
          hidden_models: ["claude-sonnet-4-5", "gpt-5.5", "moonshotai/kimi-k2", "x-ai/grok-4"],
        }),
      ]);
      const listed = registry
        .filter((entry) => entry.providerId === "openai-api")
        .map((entry) => entry.id)
        .sort();
      expect(listed).toEqual(["deepseek/deepseek-chat", "team-private-model"]);
      expect(
        findProviderQualifiedModel(registry, "deepseek/deepseek-chat", "openai-api")
          ?.providerQualifiedId,
      ).toBe("openai-api/deepseek/deepseek-chat");
      expect(findProviderQualifiedModel(registry, "gpt-5.5", "openai-api")).toBeUndefined();
    });

    it("keeps two endpoints with the same name apart in the picker", () => {
      const first = compatible({ id: "openai-api", label: "example.com" });
      const second = compatible({
        id: "endpoint-example-com",
        label: "example.com",
        discovered_models: [model("gpt-5.5"), model("only-on-second")],
      });
      const other = compatible({ id: "endpoint-other", label: "other.dev" });
      const registry = buildModelRegistry(true, [first, second, other]);
      const groupOf = (providerId: string) => [
        ...new Set(
          registry.filter((entry) => entry.providerId === providerId).map((entry) => entry.group),
        ),
      ];

      expect(groupOf("openai-api")).toEqual(["example.com"]);
      expect(groupOf("endpoint-example-com")).toEqual(["example.com (2)"]);
      expect(groupOf("endpoint-other")).toEqual(["other.dev"]);
      // The same model id on both endpoints stays addressable on each.
      expect(findProviderQualifiedModel(registry, "gpt-5.5", "openai-api")?.group).toBe(
        "example.com",
      );
      expect(
        findProviderQualifiedModel(registry, "gpt-5.5", "endpoint-example-com")?.group,
      ).toBe("example.com (2)");
    });

    it("never demotes a hand-picked or custom model behind the More disclosure", () => {
      const discovered_models = [
        model("gpt-5.5"),
        model("gpt-5.4"),
        model("gpt-5.2"),
        model("gpt-4o"),
      ];
      const legacyIds = (backend: BackendRegistrySource) =>
        buildModelRegistry(true, [backend])
          .filter((entry) => entry.providerId === "openai-api" && entry.legacy)
          .map((entry) => entry.id)
          .sort();

      // Untouched: only the two newest version bands stay primary.
      expect(legacyIds(compatible({ discovered_models }))).toEqual(["gpt-4o", "gpt-5.2"]);
      // Narrowed: what is left was chosen, so nothing is demoted.
      expect(
        legacyIds(compatible({ discovered_models, hidden_models: ["gpt-5.2"] })),
      ).toEqual([]);
      // A custom id is chosen too, while the untouched discovered models still rank.
      expect(
        legacyIds(compatible({ discovered_models, manual_models: [model("gpt-3.5-private")] })),
      ).toEqual(["gpt-4o", "gpt-5.2"]);
    });
  });
});
