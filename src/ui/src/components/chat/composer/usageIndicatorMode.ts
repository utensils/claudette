import type {
  AgentBackendConfig,
  AgentBackendKind,
} from "../../../services/tauri/agentBackends";

/**
 * What the composer's usage indicator should do for the active session.
 *
 *  - `"active"` — render the live meter.
 *  - `"hidden"` — render nothing. Used while the backend list is still
 *                 loading (no config yet for the session's selected
 *                 backend id), and for unknown backend kinds.
 */
export type UsageIndicatorMode = "active" | "hidden";

/**
 * Backend kinds the meter knows how to populate.
 *
 *  - `anthropic` / `custom_anthropic` read Claude Pro/Max subscription
 *    quotas from the Anthropic OAuth Usage API, falling back to
 *    Claudette's local token aggregate when there is no OAuth login
 *    (API-key sessions). Mirrors `is_claude_family` in
 *    `src-tauri/src/commands/usage.rs`.
 *  - `codex_*` / `antigravity` read live plan quotas from their CLIs when
 *    available, else the local aggregate.
 *  - `openai_api` / `custom_openai` / `ollama` use the local aggregate
 *    (plus OpenRouter credits for OpenRouter endpoints).
 */
const SUPPORTED_KINDS: ReadonlySet<AgentBackendKind> = new Set([
  "anthropic",
  "custom_anthropic",
  "codex_native",
  "codex_subscription",
  "antigravity",
  "openai_api",
  "custom_openai",
  "grok",
  "custom_acp",
  "ollama",
]);

/**
 * Classify the indicator render mode for a given backend.
 *
 *  - `backend == null` → `"hidden"` (backend list still loading).
 *  - Kind in [`SUPPORTED_KINDS`] → `"active"`.
 *  - Unknown kind → `"hidden"` (defensive — don't paint a meter we
 *    don't know how to populate).
 */
export function resolveIndicatorMode(
  backend: AgentBackendConfig | null | undefined,
): UsageIndicatorMode {
  if (!backend) return "hidden";
  return SUPPORTED_KINDS.has(backend.kind) ? "active" : "hidden";
}
