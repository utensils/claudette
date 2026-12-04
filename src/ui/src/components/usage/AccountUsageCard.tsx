import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { getAccountUsage } from "../../services/tauri";
import type { AccountUsageProvider, UsageSnapshot } from "../../types/usage";
import { UsageBucketList } from "./UsageBucketList";
import { formatUsageTime } from "./formatUsageTime";
import styles from "./UsagePanel.module.css";

type FetchState =
  | { status: "loading" }
  | { status: "ready"; snapshot: UsageSnapshot | null }
  | { status: "error"; error: string };

/**
 * Account-level plan quotas for a CLI-backed provider (Codex,
 * Antigravity). Fetches once on mount and again whenever `refreshToken`
 * changes; a refresh bypasses the backend's 5-minute cache. Never polls:
 * each fetch can spawn the provider's CLI.
 */
export function AccountUsageCard({
  provider,
  refreshToken = 0,
}: {
  provider: AccountUsageProvider;
  refreshToken?: number;
}) {
  const { t } = useTranslation("settings");
  const [state, setState] = useState<FetchState>({ status: "loading" });
  // The first fetch honours the cache; later ones are explicit refreshes.
  const mountedTokenRef = useRef(refreshToken);

  useEffect(() => {
    let cancelled = false;
    const force = refreshToken !== mountedTokenRef.current;
    setState((prev) =>
      prev.status === "ready" ? prev : { status: "loading" },
    );
    getAccountUsage(provider, force)
      .then((snapshot) => {
        if (!cancelled) setState({ status: "ready", snapshot });
      })
      .catch((e: unknown) => {
        if (!cancelled) setState({ status: "error", error: String(e) });
      });
    return () => {
      cancelled = true;
    };
  }, [provider, refreshToken]);

  const name = t(`usage_provider_${provider}`);
  const snapshot = state.status === "ready" ? state.snapshot : null;
  const showPlan = snapshot && snapshot.source_label !== name;

  return (
    <section className={styles.provider} aria-label={name}>
      <div className={styles.providerHeader}>
        <span className={styles.providerName}>
          {name}
          {showPlan && <span className={styles.planBadge}>{snapshot.source_label}</span>}
        </span>
        {snapshot && snapshot.fetched_at_ms > 0 && (
          <span className={styles.timestamp}>
            {t("usage_last_updated", {
              time: formatUsageTime(snapshot.fetched_at_ms),
            })}
          </span>
        )}
      </div>

      {state.status === "loading" && (
        <div className={styles.status}>{t("usage_loading")}</div>
      )}
      {state.status === "error" && <div className={styles.status}>{state.error}</div>}
      {state.status === "ready" && !snapshot && (
        <div className={styles.status}>{t(`usage_${provider}_unavailable`)}</div>
      )}
      {snapshot && (
        <>
          {snapshot.buckets.length === 0 && (
            <div className={styles.status}>{t(`usage_${provider}_unavailable`)}</div>
          )}
          <UsageBucketList buckets={snapshot.buckets} />
          {snapshot.note && <div className={styles.note}>{snapshot.note}</div>}
        </>
      )}
    </section>
  );
}
