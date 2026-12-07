import { describe, expect, it } from "vitest";
import {
  DEFAULT_CLAUDE_BACKEND,
  DEFAULT_CLAUDE_MODEL,
  isAlternativeBackendSelection,
  planAlternativeBackendDisableCleanup,
} from "./alternativeBackendCleanup";

describe("planAlternativeBackendDisableCleanup", () => {
  it("resets alternative defaults and sessions to the built-in Claude default", () => {
    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: "qwen3-coder",
      defaultBackend: "ollama",
      sessionModels: [["model:sess-1", "qwen3-coder"]],
      sessionProviders: [["model_provider:sess-1", "ollama"]],
      selectedModels: {},
      selectedProviders: {},
    });

    expect(plan).toEqual({
      defaultModel: DEFAULT_CLAUDE_MODEL,
      defaultBackend: DEFAULT_CLAUDE_BACKEND,
      resetDefault: true,
      sessionIds: ["sess-1"],
    });
  });

  it("keeps an Anthropic default and resets alternative sessions to that default", () => {
    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: "sonnet",
      defaultBackend: "anthropic",
      sessionModels: [["model:sess-1", "qwen3-coder"]],
      sessionProviders: [["model_provider:sess-1", "ollama"]],
      selectedModels: { "sess-2": "qwen2.5-coder-7b-instruct" },
      selectedProviders: { "sess-2": "openai-api" },
    });

    expect(plan.defaultModel).toBe("sonnet");
    expect(plan.resetDefault).toBe(false);
    expect(plan.sessionIds).toEqual(["sess-1", "sess-2"]);
  });

  it("keeps Codex defaults and sessions for the independent Codex gate", () => {
    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: "gpt-5.4",
      defaultBackend: "codex",
      sessionModels: [
        ["model:sess-1", "gpt-5.4"],
        ["model:sess-2", "gpt-5.5"],
      ],
      sessionProviders: [
        ["model_provider:sess-1", "codex"],
        ["model_provider:sess-2", "codex-subscription"],
      ],
      selectedModels: { "sess-3": "gpt-5.3-codex" },
      selectedProviders: { "sess-3": "codex" },
    });

    expect(plan.resetDefault).toBe(false);
    expect(plan.sessionIds).toEqual([]);
  });

  it("leaves built-in Claude sessions alone", () => {
    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: "haiku",
      defaultBackend: "anthropic",
      sessionModels: [["model:sess-1", "sonnet"]],
      sessionProviders: [["model_provider:sess-1", "anthropic"]],
      selectedModels: { "sess-2": "opus" },
      selectedProviders: { "sess-2": "anthropic" },
    });

    expect(plan.resetDefault).toBe(false);
    expect(plan.sessionIds).toEqual([]);
  });
});

describe("isAlternativeBackendSelection", () => {
  it("treats unknown Anthropic-provider models as unsafe when the feature is off", () => {
    expect(isAlternativeBackendSelection("future-gpt", "anthropic")).toBe(true);
  });

  it("treats openai-api sessions as alternative so the cleanup walker resets them", () => {
    expect(isAlternativeBackendSelection("qwen2.5-coder-7b-instruct", "openai-api")).toBe(true);

    // And the planner picks them up alongside Ollama sessions.
    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: "opus",
      defaultBackend: "anthropic",
      sessionModels: [["model:sess-1", "qwen2.5-coder-7b-instruct"]],
      sessionProviders: [["model_provider:sess-1", "openai-api"]],
      selectedModels: {},
      selectedProviders: {},
    });
    expect(plan.sessionIds).toContain("sess-1");
  });

  it("does not treat Codex providers as alternative selections", () => {
    expect(isAlternativeBackendSelection("gpt-5.4", "codex")).toBe(false);
    expect(isAlternativeBackendSelection("gpt-5.5", "codex-subscription")).toBe(false);
  });

  it("does not treat Antigravity as an alternative selection: it has its own switch", () => {
    expect(isAlternativeBackendSelection("gemini-4-neon", "antigravity")).toBe(false);

    const plan = planAlternativeBackendDisableCleanup({
      defaultModel: "gemini-4-neon",
      defaultBackend: "antigravity",
      sessionModels: [["model:sess-1", "gemini-4-neon"]],
      sessionProviders: [["model_provider:sess-1", "antigravity"]],
      selectedModels: {},
      selectedProviders: {},
    });
    expect(plan.resetDefault).toBe(false);
    expect(plan.sessionIds).toEqual([]);
  });
});
