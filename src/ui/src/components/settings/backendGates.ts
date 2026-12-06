import type { AgentBackendConfig } from "../../services/tauri";
import {
  DEFAULT_CLAUDE_BACKEND,
  DEFAULT_CLAUDE_MODEL,
  type AlternativeBackendCleanupPlan,
  type SettingEntry,
} from "./alternativeBackendCleanup";

export const ANTIGRAVITY_BACKEND = "antigravity";

export interface ProviderBackendGates {
  /** Agent providers: Ollama, OpenAI API and custom providers. */
  alternativeBackendsEnabled: boolean;
  codexEnabled: boolean;
  antigravityEnabled: boolean;
}

type GatedBackend = Pick<AgentBackendConfig, "id" | "kind">;

/**
 * The provider cards Settings → Models lists below Claude Code. Codex and
 * Antigravity each follow their own switch; every other provider follows
 * the Agent providers switch. Claude Code has its own card, and the
 * retired Codex subscription backend never lists.
 */
export function visibleProviderBackends<T extends GatedBackend>(
  backends: readonly T[],
  { alternativeBackendsEnabled, codexEnabled, antigravityEnabled }: ProviderBackendGates,
): T[] {
  return backends.filter((backend) => {
    if (backend.id === DEFAULT_CLAUDE_BACKEND || backend.kind === "codex_subscription") {
      return false;
    }
    if (backend.kind === "codex_native") return codexEnabled;
    if (backend.kind === "antigravity") return antigravityEnabled;
    return alternativeBackendsEnabled;
  });
}

export interface AntigravityGateDisableInput {
  defaultBackend: string | null;
  sessionProviders: readonly SettingEntry[];
  selectedProviders: Readonly<Record<string, string>>;
}

function settingSessionId(key: string, prefix: string): string | null {
  return key.startsWith(prefix) ? key.slice(prefix.length) : null;
}

/**
 * What to move back to Claude Code when the Antigravity switch turns off:
 * the default backend and every session whose provider is Antigravity,
 * the same way turning Codex off moves Codex sessions.
 */
export function planAntigravityGateDisable({
  defaultBackend,
  sessionProviders,
  selectedProviders,
}: AntigravityGateDisableInput): AlternativeBackendCleanupPlan {
  const sessionIds = new Set<string>();
  for (const [key, value] of sessionProviders) {
    const sessionId = settingSessionId(key, "model_provider:");
    if (sessionId && value === ANTIGRAVITY_BACKEND) sessionIds.add(sessionId);
  }
  for (const [sessionId, provider] of Object.entries(selectedProviders)) {
    if (provider === ANTIGRAVITY_BACKEND) sessionIds.add(sessionId);
  }
  return {
    defaultModel: DEFAULT_CLAUDE_MODEL,
    defaultBackend: DEFAULT_CLAUDE_BACKEND,
    resetDefault: defaultBackend === ANTIGRAVITY_BACKEND,
    sessionIds: [...sessionIds].sort(),
  };
}
