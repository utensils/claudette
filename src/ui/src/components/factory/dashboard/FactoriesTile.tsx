import { useAppStore } from "../../../stores/useAppStore";
import { LazyFactoryView, lazyView } from "../lazyView";

export { localMidnightIso, sumOverview } from "./factoriesTileModel";

// Loaded only once a factory is active or paused.
const PortfolioView = lazyView(() => import("../portfolio/PortfolioView").then((m) => m.PortfolioView));

export interface FactoriesTileProps {
  /** Scope the tile to one project's factories. */
  repositoryId?: string;
  /** Override the outer panel class when embedded outside the Dashboard. */
  className?: string;
}

/**
 * The "Factories" tile: the all-factories table (workers, what needs you,
 * health, spend against budget), one row per factory that opens its
 * Overview. Used globally on the Dashboard and scoped to a repository on
 * ProjectPage. Renders nothing, loads nothing and asks the backend nothing
 * while no matching factory is active or paused.
 */
export function FactoriesTile({ repositoryId, className }: FactoriesTileProps = {}) {
  const hasRunning = useAppStore((s) =>
    s.factories.some(
      (f) =>
        (f.status === "active" || f.status === "paused") &&
        (!repositoryId || f.repository_id === repositoryId),
    ),
  );
  if (!hasRunning) return null;
  return (
    <LazyFactoryView views={[PortfolioView]}>
      <PortfolioView repositoryId={repositoryId} className={className} />
    </LazyFactoryView>
  );
}
