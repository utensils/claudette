import { useMemo } from "react";
import { Icon } from "../ui";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { UsageBucket, UsageProviderId } from "../../types/usage";
import { claudeUsageBuckets } from "../usage/ClaudeUsageCard";
import { visibleUsageProviders } from "../usage/usageProviders";
import { tightestReadings, usageLeftBand } from "../usage/usageLeft";
import styles from "./UsageFooterButton.module.css";

/** Sidebar footer entry point for the Usage panel (`UsageModal`). Shows
 *  one small bar per provider with the tightest window's share left,
 *  from the last reading the panel or dashboard made. Never reads. */
export function UsageFooterButton({ className }: { className: string }) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const openModal = useAppStore((s) => s.openModal);
  const claudeUsage = useAppStore((s) => s.claudeCodeUsage);
  const accountUsage = useAppStore((s) => s.accountUsage);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const antigravityEnabled = useAppStore((s) => s.antigravityEnabled);

  const readings = useMemo(() => {
    const providers = visibleUsageProviders(agentBackends, codexEnabled, antigravityEnabled);
    const buckets: Partial<Record<UsageProviderId, UsageBucket[]>> = {
      codex: accountUsage.codex?.buckets,
      antigravity: accountUsage.antigravity?.buckets,
    };
    if (claudeUsage) {
      buckets.claude = claudeUsageBuckets(claudeUsage, {
        session: tSettings("usage_limit_session"),
        weekAll: tSettings("usage_limit_week_all"),
        weekSonnet: tSettings("usage_limit_week_sonnet"),
        weekOpus: tSettings("usage_limit_week_opus"),
        weekModel: (model) => tSettings("usage_limit_week_model", { model }),
        sessionModel: (model) => tSettings("usage_limit_session_model", { model }),
        pctUsed: (pct) => tSettings("usage_pct_used", { pct }),
      });
    }
    return tightestReadings(providers, buckets);
  }, [agentBackends, codexEnabled, antigravityEnabled, accountUsage, claudeUsage, tSettings]);

  const label = t("usage_button");
  const title = [
    label,
    ...readings.map((r) =>
      tSettings("usage_left_tooltip_line", {
        name: tSettings(`usage_provider_${r.provider}`),
        pct: r.pctLeft,
        label: r.label,
      }),
    ),
  ].join("\n");

  return (
    <button
      type="button"
      className={className}
      onClick={() => openModal("usage")}
      title={title}
      aria-label={title}
    >
      <Icon name="usage" size={16} />
      {readings.length > 0 && (
        <span className={styles.bars} aria-hidden="true">
          {readings.map((r) => (
            <span key={r.provider} className={styles.track}>
              <span
                className={`${styles.fill} ${styles[usageLeftBand(r.pctLeft)] ?? ""}`}
                style={{ width: `${r.pctLeft}%` }}
              />
            </span>
          ))}
        </span>
      )}
    </button>
  );
}
