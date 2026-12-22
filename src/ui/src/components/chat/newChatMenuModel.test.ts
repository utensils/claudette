import { describe, expect, it } from "vitest";
import type {
  AgentBackendConfig,
  AgentBackendKind,
} from "../../services/tauri/agentBackends";
import type { PinnedPrompt } from "../../services/tauri/pinnedPrompts";
import { buildModelRegistry } from "./modelRegistry";
import {
  deriveNewChatAgents,
  deriveNewChatOpeners,
  matchesNewChatFilter,
  newChatOpenerIconName,
  newChatPinnedPrompts,
  resolveNewChatDefaultModel,
} from "./newChatMenuModel";

function backend(
  kind: AgentBackendKind,
  id: string,
  overrides: Partial<AgentBackendConfig> = {},
): AgentBackendConfig {
  return {
    id,
    label: id,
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
    ...overrides,
  };
}

const claude = backend("anthropic", "anthropic", { label: "Claude Code" });
const codex = backend("codex_native", "codex", {
  label: "Codex",
  default_model: "gpt-5-codex",
  manual_models: [
    { id: "gpt-5-codex", label: "gpt-5-codex", context_window_tokens: 400_000, discovered: false },
  ],
});
const codexSubscription = backend("codex_subscription", "codex-subscription", {
  manual_models: [
    { id: "gpt-5", label: "gpt-5", context_window_tokens: 400_000, discovered: false },
  ],
});
const ollama = backend("ollama", "ollama", {
  label: "Ollama",
  manual_models: [
    { id: "qwen3", label: "Qwen 3", context_window_tokens: 32_000, discovered: false },
  ],
});

const antigravity = backend("antigravity", "antigravity", {
  label: "Antigravity",
  default_model: "gemini-4-neon",
  manual_models: [
    {
      id: "gemini-4-neon",
      label: "Gemini 4 Neon",
      context_window_tokens: 1_048_576,
      discovered: false,
    },
  ],
});

function agents(
  backends: AgentBackendConfig[],
  {
    defaultId = "anthropic",
    alt = false,
    codexEnabled = false,
    antigravityEnabled = false,
    defaultModel = null,
  }: {
    defaultId?: string;
    alt?: boolean;
    codexEnabled?: boolean;
    antigravityEnabled?: boolean;
    /** The `default_model` app setting. */
    defaultModel?: string | null;
  } = {},
) {
  return deriveNewChatAgents({
    agentBackends: backends,
    defaultAgentBackendId: defaultId,
    alternativeBackendsEnabled: alt,
    codexEnabled,
    antigravityEnabled,
    registry: buildModelRegistry(alt, backends, codexEnabled, antigravityEnabled),
    newChatDefault: resolveNewChatDefaultModel(defaultModel, defaultId),
  });
}

describe("deriveNewChatAgents", () => {
  it("puts the default backend first with no model override", () => {
    const rows = agents([codex, claude], { defaultId: "anthropic", codexEnabled: true });
    expect(rows.map((r) => r.backendId)).toEqual(["anthropic", "codex"]);
    expect(rows[0]).toMatchObject({ isDefault: true, model: null, label: "Claude Code" });
    // With no default_model setting a new chat opens on Opus.
    expect(rows[0].modelLabel).toBe("Opus 5.6");
  });

  it("labels the default row with the model a new chat opens on, not the backend's default_model", () => {
    // Claude Code's backend default_model is "opus"; the app's
    // default_model setting is what a plain new chat uses.
    const claudeWithOpus = { ...claude, default_model: "opus" };
    const rows = agents([claudeWithOpus], { defaultModel: "sonnet" });
    expect(rows[0]).toMatchObject({ isDefault: true, model: null, modelLabel: "Sonnet 5.6" });
    // The same resolver ComposerToolbar uses for a session with no model.
    expect(resolveNewChatDefaultModel("sonnet", "anthropic")).toEqual({
      model: "sonnet",
      provider: "anthropic",
    });
    expect(resolveNewChatDefaultModel(null, null)).toEqual({ model: "opus", provider: "anthropic" });
  });

  it("gives non-default backends their default model to apply", () => {
    const rows = agents([claude, codex], { codexEnabled: true });
    expect(rows[1]).toMatchObject({
      backendId: "codex",
      label: "Codex",
      isDefault: false,
      model: { model: "gpt-5-codex", provider: "codex" },
    });
  });

  it("lists only backends the model picker exposes", () => {
    // Codex is gated by its own flag, the subscription backend never
    // lists, and other backends need the alternative-backends flag.
    expect(agents([claude, codex, codexSubscription, ollama]).map((r) => r.backendId)).toEqual([
      "anthropic",
    ]);
    expect(
      agents([claude, codex, codexSubscription, ollama], { alt: true, codexEnabled: true }).map(
        (r) => r.backendId,
      ),
    ).toEqual(["anthropic", "codex", "ollama"]);
  });

  it("lists Antigravity on its own switch, not the alternative-backends flag", () => {
    expect(
      agents([claude, antigravity, ollama], { antigravityEnabled: true }).map((r) => r.backendId),
    ).toEqual(["anthropic", "antigravity"]);
    expect(
      agents([claude, antigravity, ollama], { alt: true }).map((r) => r.backendId),
    ).toEqual(["anthropic", "ollama"]);
  });

  it("skips disabled backends", () => {
    const disabled = { ...ollama, enabled: false };
    expect(agents([claude, disabled], { alt: true }).map((r) => r.backendId)).toEqual([
      "anthropic",
    ]);
  });

  it("falls back to a synthetic default row when the default backend isn't loaded", () => {
    expect(agents([])).toEqual([
      expect.objectContaining({ backendId: null, isDefault: true, model: null, label: null }),
    ]);
    const rows = agents([claude], { defaultId: "gone" });
    expect(rows[0]).toMatchObject({ backendId: null, isDefault: true });
    expect(rows[1]).toMatchObject({
      backendId: "anthropic",
      model: { model: "opus", provider: "anthropic" },
    });
  });
});

describe("deriveNewChatOpeners", () => {
  it("offers the editor only when one was detected and there is a worktree", () => {
    expect(deriveNewChatOpeners({ hasWorktree: true, hasEditorApp: true })).toEqual([
      "terminal",
      "file",
      "editor",
    ]);
    expect(deriveNewChatOpeners({ hasWorktree: false, hasEditorApp: true })).toEqual([
      "terminal",
      "file",
    ]);
    expect(deriveNewChatOpeners({ hasWorktree: true, hasEditorApp: false })).toEqual([
      "terminal",
      "file",
    ]);
  });
});

function pin(id: number, overrides: Partial<PinnedPrompt> = {}): PinnedPrompt {
  return {
    id,
    repo_id: null,
    display_name: `Pin ${id}`,
    prompt: `prompt ${id}`,
    auto_send: true,
    plan_mode: null,
    fast_mode: null,
    thinking_enabled: null,
    chrome_enabled: null,
    new_session: false,
    model: null,
    model_provider: null,
    sort_order: id,
    created_at: "2026-01-01T00:00:00Z",
    ...overrides,
  };
}

describe("newChatPinnedPrompts", () => {
  it("keeps only pins that open their own chat, in order", () => {
    const list = [pin(1, { new_session: true }), pin(2), pin(3, { new_session: true })];
    expect(newChatPinnedPrompts(list).map((p) => p.id)).toEqual([1, 3]);
  });
});

describe("matchesNewChatFilter", () => {
  it("matches any text case-insensitively and everything for an empty query", () => {
    expect(matchesNewChatFilter("", "Codex")).toBe(true);
    expect(matchesNewChatFilter("  ", null)).toBe(true);
    expect(matchesNewChatFilter("cod", "Claude Code", "Opus")).toBe(true);
    expect(matchesNewChatFilter("OPUS", "Claude Code", "Opus 5.5")).toBe(true);
    expect(matchesNewChatFilter("gemini", "Claude Code", null)).toBe(false);
  });
});

describe("newChatOpenerIconName", () => {
  it("uses the terminal and search glyphs for the built-in openers", () => {
    expect(newChatOpenerIconName("terminal", null)).toBe("terminal");
    expect(newChatOpenerIconName("file", "editor")).toBe("search");
  });

  it("follows the preferred app's category, so Finder is a folder opener", () => {
    expect(newChatOpenerIconName("editor", "file_manager")).toBe("folder-open");
    expect(newChatOpenerIconName("editor", "editor")).toBe("code");
    expect(newChatOpenerIconName("editor", "terminal")).toBe("terminal");
    expect(newChatOpenerIconName("editor", "ide")).toBe("system");
    expect(newChatOpenerIconName("editor", null)).toBe("code");
  });
});
