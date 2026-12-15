import { describe, expect, it } from "vitest";
import type { AgentBackendConfig } from "../../services/tauri";
import {
  WORKSPACE_NAMING_MODEL_PREFIX,
  defaultAutoNamingModel,
  namingModelOptionsForBackend,
  parseWorkspaceNamingModels,
  workspaceNamingModelKey,
} from "./workspaceNamingModel";

function makeBackend(
  overrides: Partial<AgentBackendConfig> = {},
): AgentBackendConfig {
  return {
    id: "codex",
    label: "Codex",
    kind: "codex_native",
    base_url: null,
    enabled: true,
    default_model: "gpt-6.2-sol",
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
    context_window_default: 272_000,
    model_discovery: true,
    has_secret: false,
    ...overrides,
  };
}

describe("workspaceNamingModel", () => {
  it("parses and keys per-backend naming model settings", () => {
    expect(workspaceNamingModelKey("antigravity")).toBe(
      `${WORKSPACE_NAMING_MODEL_PREFIX}antigravity`,
    );
    expect(
      parseWorkspaceNamingModels([
        ["workspace_naming_model:anthropic", "sonnet"],
        ["workspace_naming_model:antigravity", "gemini-4-carbon"],
        ["workspace_naming_model:codex", "  "],
        ["unrelated_key", "foo"],
      ]),
    ).toEqual({
      anthropic: "sonnet",
      antigravity: "gemini-4-carbon",
    });
  });

  it("picks Haiku for Claude Code by default", () => {
    const anthropic = makeBackend({
      id: "anthropic",
      label: "Claude Code",
      kind: "anthropic",
      default_model: "opus",
    });
    expect(defaultAutoNamingModel(anthropic)).toEqual({
      id: "haiku",
      label: "Haiku 4.5",
    });
  });

  it("picks the newest native small model for Codex", () => {
    const codex = makeBackend({
      id: "codex",
      kind: "codex_native",
      discovered_models: [
        { id: "glm-5.3-flash:cloud", label: "glm-5.3-flash:cloud", context_window_tokens: 1_000_000, discovered: true },
        { id: "gpt-5.6-luna", label: "GPT-5.6 Luna", context_window_tokens: 272_000, discovered: true },
        { id: "gpt-6-luna", label: "GPT-6 Luna", context_window_tokens: 272_000, discovered: true },
        { id: "gpt-6.2-sol", label: "GPT-6.2 Sol", context_window_tokens: 500_000, discovered: true },
      ],
    });
    expect(defaultAutoNamingModel(codex)).toEqual({
      id: "gpt-6-luna",
      label: "GPT-6 Luna",
    });
  });

  it("picks flash or carbon for Antigravity without choosing orchestrators", () => {
    const liveAgy = makeBackend({
      id: "antigravity",
      label: "Antigravity",
      kind: "antigravity",
      default_model: "gemini-4-neon",
      discovered_models: [
        { id: "gemini-4-neon", label: "Gemini 4 Neon", context_window_tokens: 1_048_576, discovered: true },
        { id: "gemini-4-carbon", label: "Gemini 4 Carbon", context_window_tokens: 1_048_576, discovered: true },
        { id: "gemini-pro-orchestrator-argon", label: "Orchestrator (Argon)", context_window_tokens: 1_048_576, discovered: true },
      ],
    });
    expect(defaultAutoNamingModel(liveAgy)).toEqual({
      id: "gemini-4-carbon",
      label: "Gemini 4 Carbon",
    });

    const seededAgy = makeBackend({
      id: "antigravity",
      label: "Antigravity",
      kind: "antigravity",
      default_model: "gemini-4-neon",
      manual_models: [
        { id: "gemini-4-neon", label: "Gemini 4 Neon", context_window_tokens: 1_048_576, discovered: false },
        { id: "gemini-3.8-flash", label: "Gemini 3.8 Flash", context_window_tokens: 1_048_576, discovered: false },
      ],
    });
    expect(defaultAutoNamingModel(seededAgy)).toEqual({
      id: "gemini-3.8-flash",
      label: "Gemini 3.8 Flash",
    });
  });

  it("returns null for Ollama auto so active model stays loaded", () => {
    const ollama = makeBackend({
      id: "ollama",
      label: "Ollama",
      kind: "ollama",
      discovered_models: [
        { id: "llama3.2:1b-mini", label: "llama3.2:1b-mini", context_window_tokens: 64_000, discovered: true },
      ],
    });
    expect(defaultAutoNamingModel(ollama)).toBeNull();
  });

  it("preserves a saved naming model option even if hidden or undiscovered", () => {
    const openai = makeBackend({
      id: "openai-api",
      label: "OpenAI API",
      kind: "openai_api",
      default_model: "gpt-5.4",
      discovered_models: [
        { id: "gpt-5.4", label: "GPT-5.4", context_window_tokens: 400_000, discovered: true },
        { id: "gpt-5.4-mini", label: "GPT-5.4 Mini", context_window_tokens: 400_000, discovered: true },
      ],
      hidden_models: ["gpt-5.4-mini"],
    });
    const options = namingModelOptionsForBackend(openai, "gpt-5.4-mini");
    expect(options.map((o) => o.id)).toEqual(["gpt-5.4", "gpt-5.4-mini"]);
    expect(options[1]?.label).toBe("GPT-5.4 Mini");
  });
});
