import { useEffect, useState } from "react";
import { useAppStore } from "../../stores/useAppStore";
import {
  getAnalyticsMetrics,
  getDashboardMetrics,
  getWorkspaceUsageTotals,
} from "../../services/tauri/metrics";
import type { MetricsRange } from "../../types/metrics";

const REFRESH_MS = 30_000;

/**
 * Keep the dashboard and analytics metrics fresh for `range`, writing them
 * through the existing setters so every metrics widget reads one copy. A
 * response for a range the user has already left is dropped.
 *
 * Returns whether the stored dashboard metrics answer `range` yet. Until
 * the first response for a newly picked range lands, the store still holds
 * the previous range's numbers, so the tiles show a placeholder instead.
 */
export function useRangedMetrics(range: MetricsRange): { ready: boolean } {
  const setDashboardMetrics = useAppStore((s) => s.setDashboardMetrics);
  const setAnalyticsMetrics = useAppStore((s) => s.setAnalyticsMetrics);
  const [loadedRange, setLoadedRange] = useState<MetricsRange | null>(null);

  useEffect(() => {
    let current = true;
    const load = () => {
      getDashboardMetrics(range)
        .then((m) => {
          if (!current) return;
          setDashboardMetrics(m);
          setLoadedRange(range);
        })
        .catch((e) => {
          if (current) useAppStore.setState({ metricsError: String(e) });
        });
      getAnalyticsMetrics(range)
        .then((m) => {
          if (current) setAnalyticsMetrics(m);
        })
        .catch((e) => {
          if (current) useAppStore.setState({ metricsError: String(e) });
        });
    };
    load();
    const interval = setInterval(load, REFRESH_MS);
    return () => {
      current = false;
      clearInterval(interval);
    };
  }, [range, setDashboardMetrics, setAnalyticsMetrics]);

  return { ready: loadedRange === range };
}

/**
 * Per-workspace cost for the cards and group totals, keyed by workspace id.
 * `null` while loading or when the backend can't answer (an older build
 * without `get_workspace_usage_totals`): callers hide cost figures then.
 */
export function useWorkspaceCosts(
  idsKey: string,
  range: MetricsRange,
): Record<string, number> | null {
  const [costs, setCosts] = useState<{ key: string; value: Record<string, number> | null }>({
    key: "",
    value: null,
  });
  const requestKey = `${range}|${idsKey}`;

  useEffect(() => {
    const ids = idsKey ? idsKey.split(",") : [];
    if (ids.length === 0) return;
    let current = true;
    const load = () => {
      getWorkspaceUsageTotals(ids, range)
        .then((totals) => {
          if (!current) return;
          const value: Record<string, number> = {};
          for (const [id, row] of Object.entries(totals ?? {})) {
            if (row && Number.isFinite(row.costUsd)) value[id] = row.costUsd;
          }
          setCosts({ key: requestKey, value });
        })
        .catch(() => {
          if (current) setCosts({ key: requestKey, value: null });
        });
    };
    load();
    const interval = setInterval(load, REFRESH_MS);
    return () => {
      current = false;
      clearInterval(interval);
    };
  }, [idsKey, range, requestKey]);

  return costs.key === requestKey ? costs.value : null;
}
