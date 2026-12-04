import { describe, expect, it } from "vitest";

import type {
  AgentBackendConfig,
  AgentBackendKind,
  AgentBackendRuntimeHarness,
} from "../../../services/tauri/agentBackends";
import { resolveIndicatorMode } from "./usageIndicatorMode";

function makeBackend(
  kind: AgentBackendKind,
  runtimeHarness?: AgentBackendRuntimeHarness | null,
): AgentBackendConfig {
  return {
    id: `id-${kind}`,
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
    runtime_harness: runtimeHarness ?? null,
  };
}

describe("resolveIndicatorMode", () => {
  it("hides when no backend is loaded", () => {
    expect(resolveIndicatorMode(null)).toBe("hidden");
    expect(resolveIndicatorMode(undefined)).toBe("hidden");
  });

  it("Claude-family kinds are active with no opt-in", () => {
    // Claude Code Usage graduated out of Experimental: Anthropic and
    // Custom Anthropic sessions render the live meter directly.
    for (const kind of ["anthropic", "custom_anthropic"] as AgentBackendKind[]) {
      expect(resolveIndicatorMode(makeBackend(kind))).toBe("active");
    }
  });

  it("every supported non-Claude kind is active", () => {
    const kinds: AgentBackendKind[] = [
      "codex_native",
      "codex_subscription",
      "antigravity",
      "openai_api",
      "custom_openai",
      "ollama",
    ];
    for (const kind of kinds) {
      expect(resolveIndicatorMode(makeBackend(kind))).toBe("active");
    }
  });

  it("a harness override doesn't change the decision", () => {
    expect(resolveIndicatorMode(makeBackend("ollama", "claude_code"))).toBe(
      "active",
    );
  });

  it("hides for an unknown backend kind", () => {
    const backend = {
      ...makeBackend("anthropic"),
      kind: "from_the_future" as AgentBackendKind,
    };
    expect(resolveIndicatorMode(backend)).toBe("hidden");
  });
});
