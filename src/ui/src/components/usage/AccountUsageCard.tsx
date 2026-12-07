import { useTranslation } from "react-i18next";
import type { AccountUsageProvider } from "../../types/usage";
import { UsageBucketList } from "./UsageBucketList";
import { useAccountUsage } from "./useUsageReadings";
import { formatUsageTime } from "./formatUsageTime";
import styles from "./UsagePanel.module.css";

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
  const state = useAccountUsage(provider, refreshToken);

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
