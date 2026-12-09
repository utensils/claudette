import { useAppStore } from "../../../stores/useAppStore";
import { LazyFactoryView, lazyView } from "../lazyView";

export { localMidnightIso, sumOverview } from "./factoriesTileModel";

// Loaded only once a factory is active or paused.
const PortfolioView = lazyView(() => import("../portfolio/PortfolioView").then((m) => m.PortfolioView));

/**
 * The app dashboard's "Factories" tile: the all-factories table (workers,
 * what needs you, health, spend against budget), one row per factory that
 * opens its Overview. Renders nothing, loads nothing and asks the backend
 * nothing while no factory is active or paused.
 */
export function FactoriesTile() {
  const hasRunning = useAppStore((s) =>
    s.factories.some((f) => f.status === "active" || f.status === "paused"),
  );
  if (!hasRunning) return null;
  return (
    <LazyFactoryView views={[PortfolioView]}>
      <PortfolioView />
    </LazyFactoryView>
  );
}
