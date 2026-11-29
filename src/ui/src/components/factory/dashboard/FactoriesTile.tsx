import { useAppStore } from "../../../stores/useAppStore";
import { LazyFactoryView, lazyView } from "../lazyView";

export { localMidnightIso, sumOverview } from "./factoriesTileModel";

// Loaded only once a factory is active or paused.
const FactoriesTileContents = lazyView(() =>
  import("./FactoriesTileContents").then((m) => m.FactoriesTileContents),
);

/**
 * The app dashboard's "Factories" tile: active factories, agents running,
 * tasks awaiting your approval and spend today, then one row per factory
 * that opens its board. Renders nothing, loads nothing and asks the
 * backend nothing while no factory is active or paused.
 */
export function FactoriesTile() {
  const hasRunning = useAppStore((s) =>
    s.factories.some((f) => f.status === "active" || f.status === "paused"),
  );
  if (!hasRunning) return null;
  return (
    <LazyFactoryView views={[FactoriesTileContents]}>
      <FactoriesTileContents />
    </LazyFactoryView>
  );
}
