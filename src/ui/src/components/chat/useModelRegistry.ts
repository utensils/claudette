import { useMemo } from "react";
import { useAppStore } from "../../stores/useAppStore";
import { buildModelRegistry, type Model } from "./modelRegistry";

/**
 * Returns the chat-side model registry with Claudette's cross-cutting
 * visibility gates (`alternativeBackendsEnabled` / `codexEnabled` /
 * `antigravityEnabled`)
 * already applied — always pulled from the store so no consumer
 * rebuilds what `shouldExposeBackendModels` already encodes.
 */
export function useModelRegistry(): readonly Model[] {
  const alternativeBackendsEnabled = useAppStore(
    (s) => s.alternativeBackendsEnabled,
  );
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const antigravityEnabled = useAppStore((s) => s.antigravityEnabled);
  const agentBackends = useAppStore((s) => s.agentBackends);
  return useMemo(
    () =>
      buildModelRegistry(
        alternativeBackendsEnabled,
        agentBackends,
        codexEnabled,
        antigravityEnabled,
      ),
    [alternativeBackendsEnabled, agentBackends, codexEnabled, antigravityEnabled],
  );
}
