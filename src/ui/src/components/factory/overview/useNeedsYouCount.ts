import { useAppStore } from "../../../stores/useAppStore";
import { waitingItems } from "./overviewModel";
import { useFactoryOverview, useHasOverviewReader, useNow } from "./useFactoryOverview";

/** An overview read older than this, with no screen keeping it fresh, is not trusted. */
export const OVERVIEW_TRUST_MS = 60_000;

/**
 * How many things wait on the owner of a factory: the Needs-you panel's own
 * count once the overview is read, else open owner actions plus runs asking
 * (what the status snapshot says). `null` before any status was read.
 *
 * The overview count is used while a screen keeps it fresh or it is under a
 * minute old; otherwise the snapshot's. By default it only reads the shared overview cache, so a caller that is not
 * on a factory screen (the sidebar) adds no calls; pass `load` to keep it fresh.
 */
export function useNeedsYouCount(factoryId: string, load = false): number | null {
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const { data: overview, fetchedAt } = useFactoryOverview(factoryId, load);
  const hasReader = useHasOverviewReader(factoryId);
  const now = useNow(!load, 15_000);
  // Nothing refreshes the cache once its last reader unmounts: after a minute
  // the status snapshot, which every update replaces, is the fresher source.
  const trusted = overview && (hasReader || now - fetchedAt < OVERVIEW_TRUST_MS);
  if (trusted) return waitingItems(overview.needs_you).length;
  if (!snapshot) return null;
  const asking = snapshot.active_runs.filter((r) => r.status === "needs_attention").length;
  return snapshot.open_owner_actions_total + asking;
}
