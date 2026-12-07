import { Icon } from "../ui";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { openUsageSettings } from "../../services/tauri";
import type {
  ClaudeCodeUsage,
  ExtraUsage,
  UsageBucket,
  UsageLimit,
} from "../../types/usage";
import { formatResetIn } from "../../utils/usageReset";
import { cleanClaudeAuthError, isClaudeAuthError } from "../auth/claudeAuth";
import { ClaudeCodeAuthPanel } from "../auth/ClaudeCodeAuthPanel";
import { UsageBucketList } from "./UsageBucketList";
import { formatUsageTime } from "./formatUsageTime";
import { useClaudeUsage } from "./useUsageReadings";
import styles from "./UsagePanel.module.css";

function formatTier(tier: string | null): string {
  if (!tier) return "";
  return tier.replace("default_claude_", "").replace(/_/g, " ").toUpperCase();
}

export interface ClaudeBucketLabels {
  session: string;
  weekAll: string;
  weekSonnet: string;
  weekOpus: string;
  /** "Current week (Fable)" for an API bucket like `seven_day_fable`. */
  weekModel: (model: string) => string;
  /** "Current session (Fable)" for an API bucket like `five_hour_fable`. */
  sessionModel: (model: string) => string;
  pctUsed: (pct: number) => string;
}

function titleCase(part: string): string {
  return part
    .split("_")
    .filter(Boolean)
    .map((w) => w.charAt(0).toUpperCase() + w.slice(1))
    .join(" ");
}

/** Row key and label for a bucket the backend passed through in
 *  `other_limits`. Keys match the Rust `snapshot_from_usage` mapping. */
function otherLimitRow(
  apiKey: string,
  labels: ClaudeBucketLabels,
): [string, string] {
  if (apiKey.startsWith("seven_day_")) {
    const model = apiKey.slice("seven_day_".length);
    return [`week_${model}`, labels.weekModel(titleCase(model))];
  }
  if (apiKey.startsWith("five_hour_")) {
    const model = apiKey.slice("five_hour_".length);
    return [`session_5h_${model}`, labels.sessionModel(titleCase(model))];
  }
  return [apiKey, titleCase(apiKey)];
}

/** Map the Anthropic usage payload onto the shared bucket rows. Labels
 *  come from i18n, so this stays on the frontend rather than reusing the
 *  English labels of the Rust `snapshot_from_usage`. */
export function claudeUsageBuckets(
  usage: ClaudeCodeUsage,
  labels: ClaudeBucketLabels,
): UsageBucket[] {
  const rows: [string, string, UsageLimit | null][] = [
    ["session_5h", labels.session, usage.usage.five_hour],
    ["week_all", labels.weekAll, usage.usage.seven_day],
    ["week_sonnet", labels.weekSonnet, usage.usage.seven_day_sonnet],
    ["week_opus", labels.weekOpus, usage.usage.seven_day_opus],
    ...(usage.usage.other_limits ?? []).map(
      (limit): [string, string, UsageLimit] => [
        ...otherLimitRow(limit.key, labels),
        limit,
      ],
    ),
  ];
  return rows.flatMap(([key, title, limit]) => {
    if (!limit) return [];
    const pct = Math.min(Math.max(limit.utilization, 0), 100);
    return [
      {
        key,
        label: title,
        utilization: pct / 100,
        primary_text: labels.pctUsed(Math.floor(pct)),
        secondary_text: formatResetIn(limit.resets_at),
        is_bounded: true,
        exhausted: limit.utilization >= 100,
      },
    ];
  });
}

function ExtraUsageSection({ extra }: { extra: ExtraUsage }) {
  const { t } = useTranslation("settings");
  const openManage = () => void openUsageSettings().catch(() => {});

  if (!extra.is_enabled) {
    return (
      <>
        <div className={styles.extraHeader}>
          <span>{t("usage_extra_title")}</span>
          <button type="button" className={styles.link} onClick={openManage}>
            {t("usage_extra_enable")}
          </button>
        </div>
        <div className={styles.note}>{t("usage_extra_not_enabled_hint")}</div>
      </>
    );
  }

  const hasLimit = extra.monthly_limit !== null && extra.monthly_limit !== undefined;
  const usedDollars = (extra.used_credits ?? 0) / 100;
  const limitDollars = hasLimit ? (extra.monthly_limit as number) / 100 : null;
  const pct = extra.utilization ?? 0;
  const bucket: UsageBucket = {
    key: "extra_usage",
    label: t("usage_monthly_spend"),
    utilization: hasLimit ? pct / 100 : 0,
    primary_text:
      `$${usedDollars.toFixed(2)}` +
      (limitDollars !== null ? ` / $${limitDollars.toFixed(2)}` : t("usage_unlimited")),
    secondary_text: null,
    is_bounded: hasLimit,
    exhausted: hasLimit && pct >= 100,
  };

  return (
    <>
      <div className={styles.extraHeader}>
        <span>{t("usage_extra_title")}</span>
        <button type="button" className={styles.link} onClick={openManage}>
          {t("usage_extra_manage")}
        </button>
      </div>
      <UsageBucketList buckets={[bucket]} />
    </>
  );
}

/**
 * Claude Pro/Max subscription usage, read from Anthropic's OAuth usage
 * API (cached 5 minutes on the Rust side). Auth failures render the
 * shared Claude Code sign-in panel so the user can recover in place.
 * `refreshToken` changes when the panel's Refresh button is pressed.
 */
export function ClaudeUsageCard({ refreshToken = 0 }: { refreshToken?: number }) {
  const { t } = useTranslation("settings");
  const { t: tCommon } = useTranslation("common");
  const usage = useAppStore((s) => s.claudeCodeUsage);
  const { fetch: fetchState, refetch: fetchUsage } = useClaudeUsage(refreshToken);

  const buckets = usage
    ? claudeUsageBuckets(usage, {
        session: t("usage_limit_session"),
        weekAll: t("usage_limit_week_all"),
        weekSonnet: t("usage_limit_week_sonnet"),
        weekOpus: t("usage_limit_week_opus"),
        weekModel: (model) => t("usage_limit_week_model", { model }),
        sessionModel: (model) => t("usage_limit_session_model", { model }),
        pctUsed: (pct) => t("usage_pct_used", { pct }),
      })
    : [];

  return (
    <section className={styles.provider} aria-label={t("usage_provider_claude")}>
      <div className={styles.providerHeader}>
        <span className={styles.providerName}>
          {t("usage_provider_claude")}
          {usage && (usage.subscription_type || usage.rate_limit_tier) && (
            <span className={styles.planBadge}>
              {usage.subscription_type ?? "Pro"}
              {usage.rate_limit_tier && (
                <span className={styles.planTier}>
                  {formatTier(usage.rate_limit_tier)}
                </span>
              )}
            </span>
          )}
        </span>
        {usage && (
          <span className={styles.timestamp}>
            {t("usage_last_updated", { time: formatUsageTime(usage.fetched_at) })}
          </span>
        )}
      </div>

      {fetchState.status === "loading" && !usage && (
        <div className={styles.status}>{t("usage_loading")}</div>
      )}

      {fetchState.status === "error" &&
        !usage &&
        (isClaudeAuthError(fetchState.error) ? (
          <ClaudeCodeAuthPanel
            error={fetchState.error}
            onAuthenticated={fetchUsage}
            onRetry={fetchUsage}
          />
        ) : (
          <div className={styles.status}>
            <span>{cleanClaudeAuthError(fetchState.error)}</span>
            {!fetchState.error.includes("ENV_AUTH:") && (
              <button type="button" className={styles.refreshBtn} onClick={fetchUsage}>
                <Icon name="refresh" size={14} /> {tCommon("retry")}
              </button>
            )}
          </div>
        ))}

      {usage && (
        <>
          {buckets.length === 0 && !usage.usage.extra_usage && (
            <div className={styles.status}>{t("usage_no_data")}</div>
          )}
          <UsageBucketList buckets={buckets} />
          {usage.usage.extra_usage && (
            <ExtraUsageSection extra={usage.usage.extra_usage} />
          )}
        </>
      )}
    </section>
  );
}
