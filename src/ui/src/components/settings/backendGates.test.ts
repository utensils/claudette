import { describe, expect, it } from "vitest";
import type { AgentBackendKind } from "../../services/tauri";
import {
  DEFAULT_CLAUDE_BACKEND,
  DEFAULT_CLAUDE_MODEL,
} from "./alternativeBackendCleanup";
import { planAntigravityGateDisable, visibleProviderBackends } from "./backendGates";

function backend(id: string, kind: AgentBackendKind) {
  return { id, kind };
}

const backends = [
  backend("anthropic", "anthropic"),
  backend("ollama", "ollama"),
  backend("openai-api", "openai_api"),
  backend("codex", "codex_native"),
  backend("codex-subscription", "codex_subscription"),
  backend("antigravity", "antigravity"),
];

const ids = (list: readonly { id: string }[]) => list.map((b) => b.id);

describe("visibleProviderBackends", () => {
  it("shows Antigravity on its own switch while Agent providers is off", () => {
    expect(
      ids(
        visibleProviderBackends(backends, {
          alternativeBackendsEnabled: false,
          codexEnabled: false,
          antigravityEnabled: true,
        }),
      ),
    ).toEqual(["antigravity"]);
  });

  it("hides Antigravity when its switch is off, even with Agent providers on", () => {
    expect(
      ids(
        visibleProviderBackends(backends, {
          alternativeBackendsEnabled: true,
          codexEnabled: true,
          antigravityEnabled: false,
        }),
      ),
    ).toEqual(["ollama", "openai-api", "codex"]);
  });

  it("never lists Claude Code or the retired Codex subscription", () => {
    expect(
      ids(
        visibleProviderBackends(backends, {
          alternativeBackendsEnabled: true,
          codexEnabled: true,
          antigravityEnabled: true,
        }),
      ),
    ).toEqual(["ollama", "openai-api", "codex", "antigravity"]);
  });
});

describe("planAntigravityGateDisable", () => {
  it("moves an Antigravity default and its sessions back to Claude Code", () => {
    const plan = planAntigravityGateDisable({
      defaultBackend: "antigravity",
      sessionProviders: [
        ["model_provider:sess-2", "antigravity"],
        ["model_provider:sess-3", "codex"],
        ["model:sess-4", "antigravity"],
      ],
      selectedProviders: { "sess-1": "antigravity", "sess-5": "ollama" },
    });

    expect(plan).toEqual({
      defaultModel: DEFAULT_CLAUDE_MODEL,
      defaultBackend: DEFAULT_CLAUDE_BACKEND,
      resetDefault: true,
      sessionIds: ["sess-1", "sess-2"],
    });
  });

  it("leaves other defaults alone", () => {
    const plan = planAntigravityGateDisable({
      defaultBackend: "ollama",
      sessionProviders: [],
      selectedProviders: {},
    });

    expect(plan.resetDefault).toBe(false);
    expect(plan.sessionIds).toEqual([]);
  });
});
