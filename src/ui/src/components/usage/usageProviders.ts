import type { AgentBackendConfig } from "../../services/tauri/agentBackends";
import type { UsageProviderId } from "../../types/usage";

type BackendLike = Pick<AgentBackendConfig, "kind" | "enabled">;

/**
 * Providers the Usage panel shows, in display order. Claude is always
 * listed (it is the default harness). Codex and Antigravity appear only
 * when the user can actually pick one of their models (the same gates as
 * `shouldExposeBackendModels` in the model registry), so the panel never
 * spawns a CLI the user has not opted into.
 */
export function visibleUsageProviders(
  backends: readonly BackendLike[],
  alternativeBackendsEnabled: boolean,
  codexEnabled: boolean,
): UsageProviderId[] {
  const providers: UsageProviderId[] = ["claude"];
  if (
    codexEnabled &&
    backends.some((b) => b.kind === "codex_native" && b.enabled)
  ) {
    providers.push("codex");
  }
  if (
    alternativeBackendsEnabled &&
    backends.some((b) => b.kind === "antigravity" && b.enabled)
  ) {
    providers.push("antigravity");
  }
  return providers;
}
